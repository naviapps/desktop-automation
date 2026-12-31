//! Ordered requests, independently of native execution and host scheduling.

/// Host-selected behavior after a completed operation fails or is skipped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SequenceFailureBehavior {
    /// Stop the sequence.
    Stop,
    /// Run the next request.
    Continue,
}

/// The delivery from one bounded action runner, not acknowledgement of OS effects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SequenceActionResult {
    /// The action succeeded.
    Success,
    /// The action failed.
    Failure,
    /// The action had nothing to act on.
    Skipped,
    /// The action was cancelled.
    Cancelled,
    /// The action timed out.
    TimedOut,
    /// The runner had no capacity for the action.
    Busy,
}

/// Completion describes delivery of every request, not success of every effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SequenceStatus {
    /// Requests remain.
    Running,
    /// Every request was delivered.
    Completed,
    /// A failed or skipped request ended the sequence.
    Stopped,
    /// The sequence or a request was cancelled.
    Cancelled,
    /// A request timed out.
    TimedOut,
    /// The runner had no capacity for a request.
    Busy,
}

/// Deterministic request ordering. The adapter retains action values and reports;
/// this reducer owns issuance, continuation, cancellation and aggregate success.
pub struct ActionSequence {
    count: usize,
    recorded: usize,
    outstanding: bool,
    failure_behavior: SequenceFailureBehavior,
    unsuccessful: bool,
    status: SequenceStatus,
}

impl ActionSequence {
    /// Creates a sequence of `count` requests. An empty one is already complete.
    pub fn new(count: usize, failure_behavior: SequenceFailureBehavior) -> Self {
        Self {
            count,
            recorded: 0,
            outstanding: false,
            failure_behavior,
            unsuccessful: false,
            status: if count == 0 {
                SequenceStatus::Completed
            } else {
                SequenceStatus::Running
            },
        }
    }

    /// Claims a one-based request identity exactly once. No second request may
    /// start before the current delivery has been recorded.
    pub fn next_action(&mut self) -> Option<usize> {
        if self.status != SequenceStatus::Running || self.outstanding {
            return None;
        }
        self.outstanding = true;
        Some(self.recorded + 1)
    }

    /// Invalid, repeated or late identities leave the state unchanged. Timeout,
    /// cancellation and capacity rejection always stop: an unacknowledged native
    /// worker must not overlap a later request in an allegedly ordered sequence.
    pub fn record(&mut self, id: usize, result: SequenceActionResult) -> bool {
        if self.status != SequenceStatus::Running || !self.outstanding || id != self.recorded + 1 {
            return false;
        }
        self.outstanding = false;
        self.recorded += 1;
        self.unsuccessful |= result != SequenceActionResult::Success;
        self.status = match result {
            SequenceActionResult::Cancelled => SequenceStatus::Cancelled,
            SequenceActionResult::TimedOut => SequenceStatus::TimedOut,
            SequenceActionResult::Busy => SequenceStatus::Busy,
            SequenceActionResult::Failure | SequenceActionResult::Skipped
                if self.failure_behavior == SequenceFailureBehavior::Stop =>
            {
                SequenceStatus::Stopped
            }
            _ if self.recorded == self.count => SequenceStatus::Completed,
            _ => SequenceStatus::Running,
        };
        true
    }

    /// Stops issuing work between operations. Earlier results are retained by
    /// the adapter. A completed sequence cannot be retroactively cancelled.
    pub fn cancel(&mut self) {
        if self.status == SequenceStatus::Running {
            self.status = SequenceStatus::Cancelled;
        }
    }

    /// The current status.
    pub fn status(&self) -> SequenceStatus {
        self.status
    }
    /// How many results were recorded.
    pub fn recorded_count(&self) -> usize {
        self.recorded
    }
    /// Whether every request was delivered and succeeded.
    pub fn all_actions_succeeded(&self) -> bool {
        self.status == SequenceStatus::Completed && !self.unsuccessful
    }
}
