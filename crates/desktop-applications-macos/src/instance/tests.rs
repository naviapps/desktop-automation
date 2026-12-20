use std::{cell::Cell, rc::Rc};

use super::*;

struct Record {
    process_identifier: i32,
    launch_date: Option<f64>,
    terminated: Cell<bool>,
}

impl Default for Record {
    fn default() -> Self {
        Self {
            process_identifier: 42,
            launch_date: Some(100.0),
            terminated: Cell::new(false),
        }
    }
}

impl ApplicationRecord for Rc<Record> {
    fn process_identifier(&self) -> i32 {
        self.process_identifier
    }

    fn bundle_identifier(&self) -> Option<String> {
        Some(String::from("com.example.app"))
    }

    fn launch_date(&self) -> Option<f64> {
        self.launch_date
    }

    fn is_terminated(&self) -> bool {
        self.terminated.get()
    }
}

#[test]
fn capture_requires_the_requested_live_process_and_its_launch_date() {
    for (requested_pid, record) in [
        (
            0,
            Record {
                process_identifier: 0,
                ..Record::default()
            },
        ),
        (43, Record::default()),
        (
            42,
            Record {
                terminated: Cell::new(true),
                ..Record::default()
            },
        ),
        (
            42,
            Record {
                launch_date: None,
                ..Record::default()
            },
        ),
    ] {
        assert!(RecordedInstance::capture(requested_pid, Rc::new(record)).is_none());
    }
}

#[test]
fn matches_requires_exact_launch_date_and_a_live_candidate() {
    let instance = RecordedInstance::capture(42, Rc::new(Record::default())).unwrap();
    assert_eq!(instance.process_identifier, 42);
    assert_eq!(
        instance.bundle_identifier.as_deref(),
        Some("com.example.app")
    );
    assert!(instance.matches(|| Some(Rc::new(Record::default()))));
    assert!(!instance.matches(|| None));

    for record in [
        Record {
            process_identifier: 43,
            ..Record::default()
        },
        Record {
            launch_date: Some(100.0_f64.next_up()),
            ..Record::default()
        },
        Record {
            launch_date: None,
            ..Record::default()
        },
        Record {
            terminated: Cell::new(true),
            ..Record::default()
        },
    ] {
        assert!(!instance.matches(|| Some(Rc::new(record))));
    }
}

#[test]
fn original_record_is_retained_and_termination_skips_lookup() {
    let original = Rc::new(Record::default());
    let observer = Rc::downgrade(&original);
    let instance = RecordedInstance::capture(42, original).unwrap();
    observer.upgrade().unwrap().terminated.set(true);

    assert!(!instance.matches(|| panic!("a terminated record must skip the lookup")));
    drop(instance);
    assert!(observer.upgrade().is_none());
}

#[test]
fn native_instance_can_cross_threads() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<RunningApplicationInstance>();
}
