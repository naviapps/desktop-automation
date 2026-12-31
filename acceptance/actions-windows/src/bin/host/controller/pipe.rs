use super::{Result, Snapshot, nonce, require};
use std::{
    cell::{Cell, RefCell},
    io,
    mem::size_of,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_NO_DATA, ERROR_PIPE_CONNECTED, ERROR_PIPE_LISTENING, HWND, INVALID_HANDLE_VALUE,
    },
    Security::{
        ACCESS_ALLOWED_ACE, ACL, ACL_REVISION, AddAccessAllowedAce, GetTokenInformation,
        InitializeAcl, InitializeSecurityDescriptor, SECURITY_ATTRIBUTES, SECURITY_DESCRIPTOR,
        SECURITY_MAX_SID_SIZE, SetSecurityDescriptorDacl, TOKEN_QUERY, TOKEN_USER, TokenUser,
    },
    Storage::FileSystem::{
        FILE_ALL_ACCESS, FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_INBOUND, ReadFile,
    },
    System::{
        Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId, PIPE_NOWAIT,
            PIPE_REJECT_REMOTE_CLIENTS,
        },
        Threading::{GetCurrentProcess, OpenProcessToken},
    },
    UI::WindowsAndMessaging::GetWindowThreadProcessId,
};

const MAX_LINE_BYTES: usize = 65_536;
const READ_BYTES: usize = 8192;
const MAX_READS_PER_POLL: usize = MAX_LINE_BYTES / READ_BYTES;

pub(super) struct Connection {
    name: String,
    pipe: OwnedHandle,
    peer: Cell<Option<u32>>,
    incomplete: RefCell<Vec<u8>>,
    latest: RefCell<Option<Snapshot>>,
    failure: RefCell<Option<String>>,
}

impl Connection {
    pub(super) fn new() -> Result<Self> {
        let name = format!("navi-actions-target-{}", nonce()?);
        let path: Vec<_> = format!(r"\\.\pipe\{name}")
            .encode_utf16()
            .chain([0])
            .collect();
        let pipe = create_pipe(&path)?;
        Ok(Self {
            name,
            pipe,
            peer: Cell::new(None),
            incomplete: RefCell::default(),
            latest: RefCell::default(),
            failure: RefCell::default(),
        })
    }

    pub(super) fn name(&self) -> &str {
        &self.name
    }

    pub(super) fn latest(&self) -> Option<Snapshot> {
        self.latest.borrow().clone()
    }

    /// Each poll drains a bounded number of nonblocking reads. The caller owns
    /// the overall deadline for startup, window effects, and acknowledgements.
    pub(super) fn poll(&self) -> Result<Option<Snapshot>> {
        if let Some(message) = self.failure.borrow().as_ref() {
            return Err(io::Error::other(message.clone()).into());
        }
        let result = self.read_available();
        if let Err(error) = &result {
            self.failure.replace(Some(error.to_string()));
        }
        result
    }

    fn read_available(&self) -> Result<Option<Snapshot>> {
        let Some(peer) = self.connect()? else {
            return Ok(None);
        };
        let mut buffer = [0; READ_BYTES];
        for _ in 0..MAX_READS_PER_POLL {
            let mut count = 0;
            // SAFETY: The pipe and fixed-size buffer stay live during this synchronous call.
            let read = unsafe {
                ReadFile(
                    self.pipe.as_raw_handle(),
                    buffer.as_mut_ptr(),
                    READ_BYTES as u32,
                    &raw mut count,
                    null_mut(),
                )
            };
            if read == 0 {
                let error = io::Error::last_os_error();
                if error.raw_os_error() == Some(ERROR_NO_DATA as i32) {
                    break;
                }
                return Err(error.into());
            }
            require(
                count != 0,
                "The owned target pipe closed before acknowledgement",
            )?;
            self.receive(peer, &buffer[..count as usize])?;
        }
        Ok(self.latest())
    }

    pub(super) fn snapshot(&self) -> Result<Snapshot> {
        self.poll()?
            .ok_or_else(|| io::Error::other("The owned target has not reported state").into())
    }

    fn connect(&self) -> Result<Option<u32>> {
        if let Some(peer) = self.peer.get() {
            return Ok(Some(peer));
        }
        let pipe = self.pipe.as_raw_handle();
        // SAFETY: The server owns this synchronous pipe. PIPE_NOWAIT prevents blocking.
        if unsafe { ConnectNamedPipe(pipe, null_mut()) } != 0 {
            // A disconnected instance may report success when it starts listening.
            return Ok(None);
        }
        let error = io::Error::last_os_error();
        match error.raw_os_error().map(|code| code as u32) {
            Some(ERROR_PIPE_LISTENING) => return Ok(None),
            Some(ERROR_PIPE_CONNECTED) => {}
            _ => return Err(error.into()),
        }
        let mut peer = 0;
        // SAFETY: The connected server handle and PID output are valid.
        if unsafe { GetNamedPipeClientProcessId(pipe, &raw mut peer) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        require(peer != 0, "Identify the owned target pipe peer")?;
        self.peer.set(Some(peer));
        Ok(Some(peer))
    }

    fn receive(&self, peer: u32, bytes: &[u8]) -> Result<()> {
        let mut incomplete = self.incomplete.borrow_mut();
        let mut latest = self.latest.borrow_mut();
        for part in bytes.split_inclusive(|byte| *byte == b'\n') {
            let completed = part.strip_suffix(b"\n");
            let line = completed.unwrap_or(part);
            require(
                line.len() <= MAX_LINE_BYTES - incomplete.len(),
                "Owned target snapshot exceeds its bound",
            )?;
            incomplete.extend_from_slice(line);
            if completed.is_none() {
                continue;
            }
            let snapshot: Snapshot = serde_json::from_slice(&incomplete)?;
            require(
                snapshot.process == peer && snapshot.handle != 0 && snapshot.thread != 0,
                "The target snapshot differs from the owned pipe peer",
            )?;
            if let Some(previous) = latest.as_ref() {
                require(
                    snapshot.identity() == previous.identity(),
                    "The owned target window identity changed",
                )?;
            } else {
                let mut process = 0;
                // SAFETY: The handle is used only for a read-only owner query.
                let thread =
                    unsafe { GetWindowThreadProcessId(snapshot.handle as HWND, &raw mut process) };
                require(
                    process == peer && thread == snapshot.thread,
                    "The first target snapshot does not identify an owned window",
                )?;
            }
            *latest = Some(snapshot);
            incomplete.clear();
        }
        Ok(())
    }
}

fn create_pipe(path: &[u16]) -> Result<OwnedHandle> {
    // TOKEN_USER's SID points inside the aligned buffer for the duration of the ACL construction.
    const TOKEN_WORDS: usize =
        (size_of::<TOKEN_USER>() + SECURITY_MAX_SID_SIZE as usize).div_ceil(size_of::<usize>());
    const ACL_WORDS: usize = (size_of::<ACL>() + size_of::<ACCESS_ALLOWED_ACE>()
        - size_of::<u32>()
        + SECURITY_MAX_SID_SIZE as usize)
        .div_ceil(size_of::<u32>());
    const SECURITY_DESCRIPTOR_REVISION: u32 = 1;

    let mut token = null_mut();
    // SAFETY: Use the current process and provide space for the returned token handle.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    // SAFETY: OpenProcessToken returned this owned handle.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mut user_data = [0usize; TOKEN_WORDS];
    let mut used = 0;
    // SAFETY: user_data is aligned and sized for TOKEN_USER and the largest SID.
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            user_data.as_mut_ptr().cast(),
            size_of_val(&user_data) as u32,
            &raw mut used,
        )
    } == 0
    {
        return Err(io::Error::last_os_error().into());
    }
    // SAFETY: The successful token query initialized TOKEN_USER and the referenced SID.
    let sid = unsafe { (*user_data.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    let mut acl_data = [0u32; ACL_WORDS];
    let acl = acl_data.as_mut_ptr().cast();
    let mut descriptor = SECURITY_DESCRIPTOR::default();
    let descriptor_ptr = (&raw mut descriptor).cast();
    // SAFETY: The descriptor, ACL, and token SID remain live through CreateNamedPipeW.
    // Grant access only to the caller's user SID and reject remote clients.
    let pipe = unsafe {
        if InitializeAcl(acl, size_of_val(&acl_data) as u32, ACL_REVISION) == 0
            || AddAccessAllowedAce(acl, ACL_REVISION, FILE_ALL_ACCESS, sid) == 0
            || InitializeSecurityDescriptor(descriptor_ptr, SECURITY_DESCRIPTOR_REVISION) == 0
            || SetSecurityDescriptorDacl(descriptor_ptr, 1, acl, 0) == 0
        {
            return Err(io::Error::last_os_error().into());
        }
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor_ptr,
            bInheritHandle: 0,
        };
        CreateNamedPipeW(
            path.as_ptr(),
            PIPE_ACCESS_INBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_NOWAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            0,
            MAX_LINE_BYTES as u32,
            0,
            &raw const attributes,
        )
    };
    if pipe == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error().into());
    }
    // SAFETY: CreateNamedPipeW returned one owned server handle.
    Ok(unsafe { OwnedHandle::from_raw_handle(pipe) })
}
