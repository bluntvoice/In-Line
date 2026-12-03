//! Admission and quiescence for cooperative installation maintenance.
//! This module does not grant authority to start maintenance.

mod stdio;
pub use stdio::sidecar_transport;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use windows::launch_lock_clear;
#[cfg(windows)]
pub use windows::{await_cooperative_exit, run_confirmation_if_requested};

use std::{
    sync::{Arc, Condvar, LazyLock, Mutex},
    time::Duration,
};

pub(crate) const MESSAGE: &str = "In Line 正在准备安全退出，请稍后重试。";
pub(crate) static PROCESS_ADMISSION: LazyLock<Admission> = LazyLock::new(Admission::default);

pub(crate) fn admit() -> Result<Operation, String> {
    PROCESS_ADMISSION.enter().map_err(|_| MESSAGE.to_owned())
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Open,
    Draining,
    Exiting,
}

#[derive(Default)]
struct State {
    phase: Phase,
    active: usize,
}

#[derive(Default)]
struct Inner {
    state: Mutex<State>,
    idle: Condvar,
}

#[derive(Clone, Default)]
pub struct Admission(Arc<Inner>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unavailable;

#[derive(Clone)]
pub struct Operation {
    _active: Arc<ActiveOperation>,
}

struct ActiveOperation(Arc<Inner>);

impl Drop for ActiveOperation {
    fn drop(&mut self) {
        if let Ok(mut state) = self.0.state.lock() {
            state.active -= 1;
            if state.active == 0 {
                self.0.idle.notify_all();
            }
        }
    }
}

// Only the holder of this lease can cancel or confirm the drain.
pub(crate) struct Drain {
    inner: Arc<Inner>,
    committed: bool,
}

impl Admission {
    pub fn enter(&self) -> Result<Operation, Unavailable> {
        let mut state = self.0.state.lock().map_err(|_| Unavailable)?;
        if state.phase != Phase::Open {
            return Err(Unavailable);
        }
        state.active = state.active.checked_add(1).ok_or(Unavailable)?;
        Ok(Operation {
            _active: Arc::new(ActiveOperation(self.0.clone())),
        })
    }

    pub(crate) fn begin_drain(&self) -> Result<Drain, Unavailable> {
        let mut state = self.0.state.lock().map_err(|_| Unavailable)?;
        if state.phase != Phase::Open {
            return Err(Unavailable);
        }
        state.phase = Phase::Draining;
        Ok(Drain {
            inner: self.0.clone(),
            committed: false,
        })
    }
}

impl Drain {
    pub(crate) fn wait_for_idle(&self, timeout: Duration) -> Result<bool, Unavailable> {
        let state = self.inner.state.lock().map_err(|_| Unavailable)?;
        let (state, _) = self
            .inner
            .idle
            .wait_timeout_while(state, timeout, |state| state.active != 0)
            .map_err(|_| Unavailable)?;
        Ok(state.active == 0)
    }

    pub(crate) fn commit_exit(&mut self) -> Result<(), Unavailable> {
        let mut state = self.inner.state.lock().map_err(|_| Unavailable)?;
        if state.phase != Phase::Draining || state.active != 0 {
            return Err(Unavailable);
        }
        state.phase = Phase::Exiting;
        self.committed = true;
        Ok(())
    }
}

impl Drop for Drain {
    fn drop(&mut self) {
        if !self.committed {
            if let Ok(mut state) = self.inner.state.lock() {
                state.phase = Phase::Open;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::Barrier, thread};

    #[test]
    fn work_remains_active_through_response_and_worker_cleanup() {
        let admission = Admission::default();
        let work = admission.enter().unwrap();
        let response = work.clone();
        let mut drain = admission.begin_drain().unwrap();

        assert!(admission.enter().is_err());
        assert!(admission.begin_drain().is_err());
        assert!(!drain.wait_for_idle(Duration::ZERO).unwrap());
        assert!(drain.commit_exit().is_err());
        drop(work);
        assert!(!drain.wait_for_idle(Duration::ZERO).unwrap());

        drop(response);
        assert!(drain.wait_for_idle(Duration::ZERO).unwrap());
        drain.commit_exit().unwrap();
        drop(drain);
        assert!(admission.enter().is_err());
    }

    #[test]
    fn abandoned_preparation_reopens_admission_without_losing_active_work() {
        let admission = Admission::default();
        let work = admission.enter().unwrap();
        let drain = admission.begin_drain().unwrap();
        assert!(!drain.wait_for_idle(Duration::ZERO).unwrap());
        drop(drain);

        let later_work = admission.enter().unwrap();
        let drain = admission.begin_drain().unwrap();
        drop(later_work);
        assert!(!drain.wait_for_idle(Duration::ZERO).unwrap());
        drop(work);
        assert!(drain.wait_for_idle(Duration::ZERO).unwrap());
    }

    #[test]
    fn concurrent_admission_is_either_counted_or_refused() {
        let admission = Admission::default();
        let begin = Arc::new(Barrier::new(2));
        let observed = Arc::new(Barrier::new(2));
        let caller = admission.clone();
        let start = begin.clone();
        let checked = observed.clone();
        let (send, receive) = std::sync::mpsc::channel();
        let worker = thread::spawn(move || {
            start.wait();
            let work = caller.enter();
            send.send(work.is_ok()).unwrap();
            checked.wait();
            drop(work);
        });

        begin.wait();
        let drain = admission.begin_drain().unwrap();
        let accepted = receive.recv().unwrap();
        assert_eq!(drain.wait_for_idle(Duration::ZERO).unwrap(), !accepted);
        observed.wait();
        worker.join().unwrap();
        assert!(drain.wait_for_idle(Duration::ZERO).unwrap());
    }
}
