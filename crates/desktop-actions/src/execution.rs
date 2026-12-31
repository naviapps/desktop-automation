use std::collections::BTreeMap;
/// Monotonically allocated execution identity; active identities are never reused.
pub type ExecutionId = u64;
/// ExecutionOutcome delivery chosen exactly once, independently of native task acknowledgement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionOutcome {
    /// The worker finished in time.
    Completed,
    /// The host cancelled the action.
    Cancelled,
    /// The deadline passed.
    TimedOut,
}
struct Entry {
    deadline: Option<u64>,
    terminal: Option<ExecutionOutcome>,
}
impl Entry {
    fn claim_terminal(
        &mut self,
        now: u64,
        fallback: Option<ExecutionOutcome>,
    ) -> Option<ExecutionOutcome> {
        if self.terminal.is_some() {
            return None;
        }
        self.terminal = if self.deadline.is_some_and(|deadline| now >= deadline) {
            Some(ExecutionOutcome::TimedOut)
        } else {
            fallback
        };
        self.terminal
    }
}
/// Serial host-clock reducer. A cancelled/timed-out native worker continues to
/// hold capacity until it acknowledges completion; uncooperative tasks cannot
/// make the advertised concurrency bound silently grow without limit.
pub struct ExecutionPool {
    maximum: usize,
    next: u64,
    timeout: u64,
    now: u64,
    closed: bool,
    active: BTreeMap<ExecutionId, Entry>,
}
impl ExecutionPool {
    /// Configure capacity and a default timeout. Hosts may exempt interactive selections.
    pub fn new(maximum: usize, timeout_ns: u64) -> Option<Self> {
        if maximum == 0 || timeout_ns == 0 {
            return None;
        }
        Some(Self {
            maximum,
            next: 0,
            timeout: timeout_ns,
            now: 0,
            closed: false,
            active: BTreeMap::new(),
        })
    }
    /// Reserve capacity, returning none if closed or full. Time regressions are clamped.
    pub fn reserve(&mut self, now: u64, interactive: bool) -> Option<ExecutionId> {
        self.now = self.now.max(now);
        if self.closed || self.active.len() >= self.maximum {
            return None;
        }
        self.next = self.next.checked_add(1)?;
        self.active.insert(
            self.next,
            Entry {
                deadline: if interactive {
                    None
                } else {
                    Some(self.now.saturating_add(self.timeout))
                },
                terminal: None,
            },
        );
        Some(self.next)
    }
    /// Return an absolute deadline without advancing state or delivering timeout.
    pub fn deadline(&self, id: ExecutionId) -> Option<u64> {
        self.active
            .get(&id)
            .filter(|e| e.terminal.is_none())
            .and_then(|e| e.deadline)
    }
    /// Claim cancellation, or timeout when the deadline already elapsed. Capacity
    /// remains held until the actual worker acknowledges completion.
    pub fn cancel(&mut self, id: ExecutionId, now: u64) -> Option<ExecutionOutcome> {
        self.now = self.now.max(now);
        self.active
            .get_mut(&id)?
            .claim_terminal(self.now, Some(ExecutionOutcome::Cancelled))
    }
    /// Observe one timer without trusting its scheduler to fire exactly on time.
    pub fn timeout(&mut self, id: ExecutionId, now: u64) -> bool {
        self.now = self.now.max(now);
        self.active
            .get_mut(&id)
            .and_then(|entry| entry.claim_terminal(self.now, None))
            .is_some()
    }
    /// Acknowledge actual worker completion. Deadline arbitration happens here
    /// too: a delayed timer cannot turn late native completion into success.
    pub fn finish(&mut self, id: ExecutionId, now: u64) -> Option<ExecutionOutcome> {
        self.now = self.now.max(now);
        self.active
            .remove(&id)?
            .claim_terminal(self.now, Some(ExecutionOutcome::Completed))
    }
    /// Whether this reservation has not yet delivered a terminal event.
    pub fn is_active(&self, id: ExecutionId) -> bool {
        self.active.get(&id).is_some_and(|e| e.terminal.is_none())
    }
    /// Mark elapsed deadlines once; host callbacks and native cancellation happen outside this reducer.
    pub fn expire(&mut self, now: u64) -> Vec<ExecutionId> {
        self.now = self.now.max(now);
        self.active
            .iter_mut()
            .filter_map(|(&id, entry)| entry.claim_terminal(self.now, None).map(|_| id))
            .collect()
    }
    /// Reject future reservations and claim cancellation for all unfinished deliveries.
    pub fn close(&mut self, now: u64) -> Vec<(ExecutionId, ExecutionOutcome)> {
        self.closed = true;
        self.now = self.now.max(now);
        self.active
            .iter_mut()
            .filter_map(|(&id, entry)| {
                entry
                    .claim_terminal(self.now, Some(ExecutionOutcome::Cancelled))
                    .map(|terminal| (id, terminal))
            })
            .collect()
    }
    /// Capacity held by actual workers, including those awaiting cancellation acknowledgement.
    pub fn active_count(&self) -> usize {
        self.active.len()
    }
}
