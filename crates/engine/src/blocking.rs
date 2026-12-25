//! Waits for a lock without stopping other tasks.

use std::sync::{Mutex, MutexGuard, PoisonError, TryLockError};
use tokio::runtime::{Handle, RuntimeFlavor};

/// Runs `wait`, which may take long. On a worker thread of the async runtime, the other tasks
/// of that thread move to another one first. Without that, a few waiting tasks stop every
/// request, download and timer.
pub fn waiting<T>(wait: impl FnOnce() -> T) -> T {
    match Handle::try_current() {
        Ok(runtime) if runtime.runtime_flavor() == RuntimeFlavor::MultiThread => {
            tokio::task::block_in_place(wait)
        }
        _ => wait(),
    }
}

/// Locks a mutex whose content stays valid when a task panics while it holds the lock.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    match mutex.try_lock() {
        Ok(guard) => guard,
        Err(TryLockError::Poisoned(err)) => err.into_inner(),
        Err(TryLockError::WouldBlock) => {
            waiting(|| mutex.lock().unwrap_or_else(PoisonError::into_inner))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    #[tokio::test(flavor = "multi_thread", worker_threads = 1)]
    async fn a_task_that_waits_for_a_lock_stops_no_other_task() {
        const HELD: Duration = Duration::from_millis(800);
        let mutex = Arc::new(Mutex::new(()));
        let (held, is_held) = std::sync::mpsc::channel();
        let owner = mutex.clone();
        let holder = std::thread::spawn(move || {
            let _guard = lock(&owner);
            held.send(()).unwrap();
            std::thread::sleep(HELD);
        });
        is_held.recv().unwrap();
        let waiting = tokio::spawn(async move { drop(lock(&mutex)) });
        let started = Instant::now();
        // The only worker thread must stay free for these.
        for _ in 0..5 {
            tokio::spawn(tokio::time::sleep(Duration::from_millis(20)))
                .await
                .unwrap();
        }
        assert!(started.elapsed() < HELD / 2, "{:?}", started.elapsed());
        waiting.await.unwrap();
        holder.join().unwrap();
    }

    #[test]
    fn a_panic_does_not_spoil_the_lock() {
        let mutex = Arc::new(Mutex::new(1));
        let owner = mutex.clone();
        let panicked = std::thread::spawn(move || {
            let _guard = lock(&owner);
            panic!("while the lock is held");
        });
        assert!(panicked.join().is_err());
        assert_eq!(*lock(&mutex), 1);
    }
}
