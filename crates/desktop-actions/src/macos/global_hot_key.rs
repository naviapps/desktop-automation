use crate::ModifierFlags;
use objc2::MainThreadMarker;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::{NonNull, null_mut};
use std::rc::Rc;

const SIGNATURE: u32 = u32::from_be_bytes(*b"NvHK");
const CLASS_KEYBOARD: u32 = u32::from_be_bytes(*b"keyb");
const PARAM_DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");
const TYPE_HOT_KEY_ID: u32 = u32::from_be_bytes(*b"hkid");
const HOT_KEY_PRESSED: u32 = 5;
const HOT_KEY_RELEASED: u32 = 6;
const EVENT_NOT_HANDLED: i32 = -9874;

#[repr(C)]
struct EventTypeSpec {
    class: u32,
    kind: u32,
}

#[derive(Clone, Copy)]
#[repr(C)]
struct EventHotKeyId {
    signature: u32,
    id: u32,
}

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn GetEventDispatcherTarget() -> *mut c_void;
    fn InstallEventHandler(
        target: *mut c_void,
        callback: extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> i32,
        event_count: usize,
        event_types: *const EventTypeSpec,
        context: *mut c_void,
        handler: *mut *mut c_void,
    ) -> i32;
    fn RemoveEventHandler(handler: *mut c_void) -> i32;
    fn RegisterEventHotKey(
        key_code: u32,
        modifiers: u32,
        id: EventHotKeyId,
        target: *mut c_void,
        options: u32,
        hot_key: *mut *mut c_void,
    ) -> i32;
    fn UnregisterEventHotKey(hot_key: *mut c_void) -> i32;
    fn GetEventKind(event: *mut c_void) -> u32;
    fn GetEventParameter(
        event: *mut c_void,
        name: u32,
        desired_type: u32,
        actual_type: *mut u32,
        buffer_size: usize,
        actual_size: *mut usize,
        data: *mut c_void,
    ) -> i32;
}

/// A failure to register a macOS global hot key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum GlobalHotKeyError {
    /// Registration must run on the main thread.
    NotMainThread,
    /// A native target, handle, or fresh event identifier is unavailable.
    Unavailable,
    /// The macOS Event Manager returned an `OSStatus` error.
    NativeStatus(i32),
}

impl fmt::Display for GlobalHotKeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotMainThread => f.write_str("global hot keys require the macOS main thread"),
            Self::Unavailable => f.write_str("global hot key registration is unavailable"),
            Self::NativeStatus(status) => {
                write!(f, "global hot key registration failed ({status})")
            }
        }
    }
}

impl std::error::Error for GlobalHotKeyError {}

/// Owns a macOS global hot key and unregisters it on drop.
///
/// Keep the registration on the main thread and run the host's macOS event
/// loop to receive callbacks. The callback runs on the main thread when the
/// key is released and may drop or replace its registration.
#[must_use = "dropping the registration unregisters the global hot key"]
pub struct GlobalHotKey {
    id: u32,
    reference: NonNull<c_void>,
    _main: MainThreadMarker,
}

impl GlobalHotKey {
    /// Registers a macOS virtual key code with modifier keys. [`macos_key_code`] has the code of a
    /// [`KeyStroke`](crate::KeyStroke).
    ///
    /// [`macos_key_code`]: crate::macos_key_code
    ///
    /// The combination must be unique within this process. To replace it with
    /// a different combination, register the new hot key before dropping the
    /// previous one so a failed attempt leaves the previous hot key active.
    pub fn register(
        key_code: u16,
        modifiers: ModifierFlags,
        on_release: impl Fn() + 'static,
    ) -> Result<Self, GlobalHotKeyError> {
        let main = MainThreadMarker::new().ok_or(GlobalHotKeyError::NotMainThread)?;
        // SAFETY: The marker proves access is on the main thread.
        let target = NonNull::new(unsafe { GetEventDispatcherTarget() })
            .ok_or(GlobalHotKeyError::Unavailable)?;
        let on_release: Callback = Rc::new(on_release);
        REGISTRATIONS
            .try_with(|registrations| {
                let mut registrations = registrations.borrow_mut();
                // Never reuse an ID. A queued event for an old hot key must
                // remain distinguishable from events for a new registration.
                let id = registrations
                    .last_id
                    .checked_add(1)
                    .ok_or(GlobalHotKeyError::Unavailable)?;
                registrations.last_id = id;
                registrations.install_handler(target)?;

                let mut reference = null_mut();
                let event_id = EventHotKeyId {
                    signature: SIGNATURE,
                    id,
                };
                // SAFETY: This is the main thread, target is the dispatcher's
                // target, and reference is writable for the duration of the call.
                let status = unsafe {
                    RegisterEventHotKey(
                        key_code.into(),
                        carbon_modifiers(modifiers),
                        event_id,
                        target.as_ptr(),
                        0,
                        &mut reference,
                    )
                };
                let reference = native_reference(status, reference).inspect_err(|_| {
                    registrations.remove_idle_handler();
                })?;
                registrations.callbacks.insert(id, Rc::clone(&on_release));
                Ok(Self {
                    id,
                    reference,
                    _main: main,
                })
            })
            .map_err(|_| GlobalHotKeyError::Unavailable)?
    }
}

impl Drop for GlobalHotKey {
    fn drop(&mut self) {
        let callback = REGISTRATIONS
            .try_with(|registrations| registrations.borrow_mut().callbacks.remove(&self.id));
        // SAFETY: The main-thread-only owner holds the reference returned by
        // Carbon and unregisters it exactly once. Drop first detaches delivery.
        unsafe { UnregisterEventHotKey(self.reference.as_ptr()) };
        let _ = REGISTRATIONS.try_with(|registrations| {
            registrations.borrow_mut().remove_idle_handler();
        });
        // Drop user captures after releasing the registry borrow.
        drop(callback);
    }
}

type Callback = Rc<dyn Fn()>;

struct Registrations {
    last_id: u32,
    handler: Option<NonNull<c_void>>,
    callbacks: BTreeMap<u32, Callback>,
}

thread_local! {
    static REGISTRATIONS: RefCell<Registrations> = const { RefCell::new(Registrations {
        last_id: 0,
        handler: None,
        callbacks: BTreeMap::new(),
    }) };
}

impl Registrations {
    fn install_handler(&mut self, target: NonNull<c_void>) -> Result<(), GlobalHotKeyError> {
        if self.handler.is_none() {
            let events = [HOT_KEY_PRESSED, HOT_KEY_RELEASED].map(|kind| EventTypeSpec {
                class: CLASS_KEYBOARD,
                kind,
            });
            let mut handler = null_mut();
            // SAFETY: This is the main thread, events and handler are valid
            // for the call, and the callback needs no borrowed user data.
            let status = unsafe {
                InstallEventHandler(
                    target.as_ptr(),
                    receive_hot_key,
                    events.len(),
                    events.as_ptr(),
                    null_mut(),
                    &mut handler,
                )
            };
            self.handler = Some(native_reference(status, handler)?);
        }
        Ok(())
    }

    fn remove_idle_handler(&mut self) {
        if self.callbacks.is_empty()
            && let Some(handler) = self.handler.take()
        {
            // SAFETY: This is the main thread and the handler has been taken
            // out of the registry. Carbon allows removal inside the callback.
            unsafe { RemoveEventHandler(handler.as_ptr()) };
        }
    }
}

fn carbon_modifiers(modifiers: ModifierFlags) -> u32 {
    [
        (ModifierFlags::META, 0x100),
        (ModifierFlags::SHIFT, 0x200),
        (ModifierFlags::ALT, 0x800),
        (ModifierFlags::CONTROL, 0x1000),
        (ModifierFlags::FUNCTION, 0x2_0000),
    ]
    .into_iter()
    .filter(|&(flag, _)| modifiers.contains(flag))
    .fold(0, |mask, (_, bit)| mask | bit)
}

fn native_reference(
    status: i32,
    reference: *mut c_void,
) -> Result<NonNull<c_void>, GlobalHotKeyError> {
    if status != 0 {
        return Err(GlobalHotKeyError::NativeStatus(status));
    }
    NonNull::new(reference).ok_or(GlobalHotKeyError::Unavailable)
}

extern "C" fn receive_hot_key(_: *mut c_void, event: *mut c_void, _: *mut c_void) -> i32 {
    if MainThreadMarker::new().is_none() || event.is_null() {
        return EVENT_NOT_HANDLED;
    }
    let mut id = EventHotKeyId {
        signature: 0,
        id: 0,
    };
    let mut actual_size = 0;
    // SAFETY: Carbon supplies a live event for the callback. The requested
    // parameter type matches the C-layout output and its exact byte count.
    let status = unsafe {
        GetEventParameter(
            event,
            PARAM_DIRECT_OBJECT,
            TYPE_HOT_KEY_ID,
            null_mut(),
            size_of::<EventHotKeyId>(),
            &mut actual_size,
            (&raw mut id).cast(),
        )
    };
    if status != 0 || actual_size != size_of::<EventHotKeyId>() {
        return EVENT_NOT_HANDLED;
    }
    // SAFETY: Carbon supplies a live event for the callback.
    dispatch_hot_key(id, unsafe { GetEventKind(event) })
}

fn dispatch_hot_key(id: EventHotKeyId, kind: u32) -> i32 {
    if id.signature != SIGNATURE || !matches!(kind, HOT_KEY_PRESSED | HOT_KEY_RELEASED) {
        return EVENT_NOT_HANDLED;
    }
    // A callback can replace or drop its own registration. Keep it alive
    // through invocation without holding a borrow of the registry.
    let callback = REGISTRATIONS
        .try_with(|registrations| {
            registrations
                .try_borrow()
                .ok()?
                .callbacks
                .get(&id.id)
                .cloned()
        })
        .ok()
        .flatten();
    let Some(callback) = callback else {
        return EVENT_NOT_HANDLED;
    };
    if kind == HOT_KEY_RELEASED {
        let _ = catch_unwind(AssertUnwindSafe(move || callback()));
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn dispatch_checks_signature_and_id_and_calls_only_on_release() {
        let id = EventHotKeyId {
            signature: SIGNATURE,
            id: 1,
        };
        let releases = Rc::new(Cell::new(0));
        let count = Rc::clone(&releases);
        REGISTRATIONS.with_borrow_mut(|registrations| {
            registrations.callbacks.insert(
                id.id,
                Rc::new(move || {
                    REGISTRATIONS.with_borrow_mut(|registrations| {
                        registrations.callbacks.remove(&id.id);
                    });
                    count.set(count.get() + 1);
                }),
            );
        });

        let foreign = EventHotKeyId { signature: 0, ..id };
        let stale = EventHotKeyId { id: 2, ..id };
        assert_eq!(
            dispatch_hot_key(foreign, HOT_KEY_RELEASED),
            EVENT_NOT_HANDLED
        );
        assert_eq!(dispatch_hot_key(stale, HOT_KEY_RELEASED), EVENT_NOT_HANDLED);
        assert_eq!(dispatch_hot_key(id, HOT_KEY_PRESSED), 0);
        assert_eq!(releases.get(), 0);
        assert_eq!(dispatch_hot_key(id, HOT_KEY_RELEASED), 0);
        assert_eq!(releases.get(), 1);
        assert_eq!(dispatch_hot_key(id, HOT_KEY_RELEASED), EVENT_NOT_HANDLED);
    }

    #[test]
    fn registration_requires_the_main_thread() {
        let error =
            std::thread::spawn(|| GlobalHotKey::register(0, ModifierFlags::NONE, || {}).err())
                .join()
                .unwrap();
        assert_eq!(error, Some(GlobalHotKeyError::NotMainThread));
    }
}
