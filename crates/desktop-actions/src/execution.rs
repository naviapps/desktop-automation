use std::collections::BTreeMap;

/// Identifies an execution of one [`ExecutionPool`]. It is never used again.
pub type ExecutionId = u64;
/// How an execution ended for the host. Each execution has one outcome, even if its worker
/// finishes later.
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
/// Limits how many actions run at once and for how long.
///
/// The pool only keeps the books: it starts no workers and reads no clock. Pass the current time
/// of one monotonic clock in nanoseconds to every method. An earlier time than before counts as no
/// change.
///
/// A cancelled or late worker keeps its place until [`ExecutionPool::finish`], so workers that
/// ignore cancellation cannot pile up.
pub struct ExecutionPool {
    maximum: usize,
    next: u64,
    timeout: u64,
    now: u64,
    closed: bool,
    active: BTreeMap<ExecutionId, Entry>,
}
impl ExecutionPool {
    /// Creates a pool for `maximum` workers at once, with a time limit for each. It is `None` if
    /// either is zero.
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
    /// Takes a place, or returns `None` if the pool is full or closed. An `interactive` execution,
    /// which waits for the user, has no time limit.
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
    /// When an execution times out, or `None` if it has no time limit or has ended.
    pub fn deadline(&self, id: ExecutionId) -> Option<u64> {
        self.active
            .get(&id)
            .filter(|e| e.terminal.is_none())
            .and_then(|e| e.deadline)
    }
    /// Ends an execution early. The result is its outcome, which is `TimedOut` if the time was
    /// already up, or `None` if it had ended before. The worker keeps its place.
    pub fn cancel(&mut self, id: ExecutionId, now: u64) -> Option<ExecutionOutcome> {
        self.now = self.now.max(now);
        self.active
            .get_mut(&id)?
            .claim_terminal(self.now, Some(ExecutionOutcome::Cancelled))
    }
    /// Ends an execution if its time is up. Call it when a timer for the deadline fires. The result
    /// is whether this call ended the execution.
    pub fn timeout(&mut self, id: ExecutionId, now: u64) -> bool {
        self.now = self.now.max(now);
        self.active
            .get_mut(&id)
            .and_then(|entry| entry.claim_terminal(self.now, None))
            .is_some()
    }
    /// Gives back the place of a worker that has returned. The result is the outcome, which is
    /// `TimedOut` if the worker was late, or `None` if the execution had ended before.
    pub fn finish(&mut self, id: ExecutionId, now: u64) -> Option<ExecutionOutcome> {
        self.now = self.now.max(now);
        self.active
            .remove(&id)?
            .claim_terminal(self.now, Some(ExecutionOutcome::Completed))
    }
    /// Whether an execution has not ended yet.
    pub fn is_active(&self, id: ExecutionId) -> bool {
        self.active.get(&id).is_some_and(|e| e.terminal.is_none())
    }
    /// Ends every execution whose time is up and returns them. Cancel their workers.
    pub fn expire(&mut self, now: u64) -> Vec<ExecutionId> {
        self.now = self.now.max(now);
        self.active
            .iter_mut()
            .filter_map(|(&id, entry)| entry.claim_terminal(self.now, None).map(|_| id))
            .collect()
    }
    /// Ends every execution and refuses new ones. The result has the executions that this ended.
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
    /// How many places are taken, including those of ended executions whose workers still run.
    pub fn active_count(&self) -> usize {
        self.active.len()
    }
}
