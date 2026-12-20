use std::sync::{Mutex, PoisonError};

use crate::opening::ApplicationOpeningError;

type OpeningResult = Result<bool, ApplicationOpeningError>;
type Completion = Box<dyn FnOnce(OpeningResult) + Send>;

#[derive(Default)]
enum State {
    #[default]
    Ready,
    Waiting(Completion),
    Finished(Option<OpeningResult>),
}

/// Arbitrates cancellation and the AppKit callback for one opening request.
/// The first terminal result wins and delivery runs outside the lock on the
/// thread that claims the result.
#[derive(Default)]
pub struct ApplicationOpeningRequest {
    state: Mutex<State>,
}

impl ApplicationOpeningRequest {
    pub fn new() -> Self {
        Self::default()
    }

    /// Installs the completion and commits dispatch. A result that arrived before
    /// dispatch is delivered immediately and returns false. Repeated calls return
    /// false and discard their completion.
    pub fn begin(&self, completion: impl FnOnce(OpeningResult) + Send + 'static) -> bool {
        let result = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            match &mut *state {
                State::Ready => {
                    *state = State::Waiting(Box::new(completion));
                    return true;
                }
                State::Waiting(_) => None,
                State::Finished(result) => result.take(),
            }
        };
        if let Some(result) = result {
            completion(result);
        }
        false
    }

    /// Ends the wait immediately when cancellation wins.
    pub fn cancel(&self) {
        self.finish(Err(ApplicationOpeningError::Cancelled));
    }

    /// Records AppKit's acceptance result if the request is still pending.
    pub fn complete(&self, accepted: bool) {
        self.finish(Ok(accepted));
    }

    fn finish(&self, result: OpeningResult) {
        let completion = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            match std::mem::replace(&mut *state, State::Finished(None)) {
                State::Ready => {
                    *state = State::Finished(Some(result));
                    return;
                }
                State::Waiting(completion) => completion,
                finished @ State::Finished(_) => {
                    *state = finished;
                    return;
                }
            }
        };
        completion(result);
    }
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{Arc, Barrier, mpsc},
        thread,
    };

    use super::*;

    #[test]
    fn cancellation_before_begin_skips_dispatch_and_delivers_once() {
        let request = ApplicationOpeningRequest::new();
        let (send, receive) = mpsc::channel();

        request.cancel();
        request.complete(true);
        assert!(!request.begin(move |result| send.send(result).unwrap()));
        assert!(!request.begin(|_| panic!("duplicate begin delivered a result")));
        request.complete(false);
        request.cancel();

        assert_eq!(
            receive.try_recv(),
            Ok(Err(ApplicationOpeningError::Cancelled))
        );
        assert_eq!(receive.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }

    #[test]
    fn cancellation_delivers_before_late_callbacks_and_keeps_requests_independent() {
        let request = ApplicationOpeningRequest::new();
        let (send, receive) = mpsc::channel();
        let next = ApplicationOpeningRequest::new();
        let (send_next, receive_next) = mpsc::channel();

        assert!(request.begin(move |result| send.send(result).unwrap()));
        request.cancel();
        assert_eq!(
            receive.try_recv(),
            Ok(Err(ApplicationOpeningError::Cancelled))
        );
        assert_eq!(receive.try_recv(), Err(mpsc::TryRecvError::Disconnected));

        assert!(next.begin(move |result| send_next.send(result).unwrap()));
        request.complete(true);
        request.complete(false);
        assert_eq!(receive_next.try_recv(), Err(mpsc::TryRecvError::Empty));

        next.complete(false);
        assert_eq!(receive_next.try_recv(), Ok(Ok(false)));
    }

    #[test]
    fn completion_wins_later_cancellation_and_duplicate_callbacks() {
        for accepted in [true, false] {
            let request = ApplicationOpeningRequest::new();
            let (send, receive) = mpsc::channel();

            assert!(request.begin(move |result| send.send(result).unwrap()));
            assert!(!request.begin(|_| panic!("duplicate begin replaced the completion")));
            request.complete(accepted);
            request.cancel();
            request.complete(!accepted);

            assert_eq!(receive.try_recv(), Ok(Ok(accepted)));
            assert_eq!(receive.try_recv(), Err(mpsc::TryRecvError::Disconnected));
        }
    }

    #[test]
    fn dropping_pending_and_duplicate_completions_releases_captures_without_delivery() {
        let request = ApplicationOpeningRequest::new();
        let (send, receive) = mpsc::channel();
        let (send_duplicate, receive_duplicate) = mpsc::channel();

        assert!(request.begin(move |result| send.send(result).unwrap()));
        assert!(!request.begin(move |result| send_duplicate.send(result).unwrap()));
        assert_eq!(
            receive_duplicate.try_recv(),
            Err(mpsc::TryRecvError::Disconnected)
        );
        assert_eq!(receive.try_recv(), Err(mpsc::TryRecvError::Empty));

        drop(request);
        assert_eq!(receive.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }

    #[test]
    fn concurrent_cancellation_and_completion_deliver_once() {
        for _ in 0..64 {
            let request = ApplicationOpeningRequest::new();
            let (send, receive) = mpsc::channel();
            let start = Barrier::new(2);
            assert!(request.begin(move |result| send.send(result).unwrap()));

            thread::scope(|scope| {
                scope.spawn(|| {
                    start.wait();
                    request.cancel();
                });
                scope.spawn(|| {
                    start.wait();
                    request.complete(true);
                });
            });

            assert!(matches!(
                receive.try_recv(),
                Ok(Ok(true) | Err(ApplicationOpeningError::Cancelled))
            ));
            assert_eq!(receive.try_recv(), Err(mpsc::TryRecvError::Disconnected));
        }
    }

    #[test]
    fn delivery_allows_reentrant_cancellation_and_completion() {
        for cancel_before_begin in [false, true] {
            let request = Arc::new(ApplicationOpeningRequest::new());
            let reentrant = Arc::clone(&request);
            let (send, receive) = mpsc::channel();
            if cancel_before_begin {
                request.cancel();
            }

            let dispatch = request.begin(move |result| {
                assert!(reentrant.state.try_lock().is_ok());
                reentrant.cancel();
                reentrant.complete(false);
                send.send(result).unwrap();
            });
            assert_ne!(dispatch, cancel_before_begin);
            request.complete(true);

            let expected = if cancel_before_begin {
                Err(ApplicationOpeningError::Cancelled)
            } else {
                Ok(true)
            };
            assert_eq!(receive.try_recv(), Ok(expected));
            assert_eq!(receive.try_recv(), Err(mpsc::TryRecvError::Disconnected));
        }
    }
}
