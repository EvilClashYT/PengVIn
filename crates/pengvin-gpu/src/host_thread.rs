use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const RETRY: Duration = Duration::from_secs(1);

/// A helper thread started on first use. One that could not start is tried again when next needed, `RETRY` apart.
pub(crate) struct Helper {
    running: AtomicBool,
    failed: Mutex<Option<Instant>>,
}

impl Helper {
    pub(crate) const fn new() -> Self {
        Self { running: AtomicBool::new(false), failed: Mutex::new(None) }
    }

    pub(crate) fn running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    /// Whether the thread runs, after `start` if it does not yet. Only the first failure is told, as `lost`.
    pub(crate) fn ensure(&self, lost: &str, start: impl FnOnce() -> io::Result<()>) -> bool {
        if self.running() {
            return true;
        }
        let mut failed = self.failed.lock().unwrap_or_else(PoisonError::into_inner);
        if self.running() {
            return true;
        }
        if failed.is_some_and(|at| at.elapsed() < RETRY) {
            return false;
        }
        match start() {
            Ok(()) => self.running.store(true, Ordering::Release),
            Err(error) => {
                if failed.is_none() {
                    tracing::error!(%error, "{lost}");
                }
                *failed = Some(Instant::now());
            }
        }
        self.running()
    }
}

/// Own TEB with its own `StackBase`/`StackLimit`: a thread on the parent's GS base would make MSVC's `__chkstk`
/// in a PE image probe the parent's stack limit down into its guard page.
pub(crate) fn spawn<F, T>(
    class: pengvin_linux::thread::Class,
    name: impl Into<String>,
    f: F,
) -> io::Result<JoinHandle<Result<T, u32>>>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    pengvin_win32::thread::spawn_with_teb(class, &name.into(), 0, f)
}
