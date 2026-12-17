//! CLAP asks that a plugin be made, set up, saved and shown on one thread, the host's main
//! thread: in the desktop app the interface's, which names itself with [`claim`] and runs what
//! other threads leave for it with [`pump`] every frame. A worker that loads a plugin (the
//! stretch worker, an offline render) hands the work over with [`run`] and waits for it. Where
//! nothing claimed the main thread (the command line, a test) the work runs where it is asked for.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};
use std::thread::ThreadId;
use std::time::Duration;

type Job = Box<dyn FnOnce() + Send>;

static MAIN: OnceLock<ThreadId> = OnceLock::new();
static JOBS: Mutex<VecDeque<Job>> = Mutex::new(VecDeque::new());

/// How long a worker waits for the main thread to take its work before it gives up on it.
const PATIENCE: Duration = Duration::from_secs(20);

/// Names the calling thread the main thread, once for the process.
pub fn claim() {
    let _ = MAIN.set(std::thread::current().id());
}

/// Whether the calling thread may make main-thread calls into plugins.
pub fn here() -> bool {
    MAIN.get().is_none_or(|main| *main == std::thread::current().id())
}

/// Runs `f` on the main thread and hands back what it made: at once on the main thread, else
/// once the main thread [`pump`]s. `Err` when the main thread did not get to it in time.
pub fn run<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> Result<R, String> {
    if here() {
        return Ok(f());
    }
    let done: Arc<(Mutex<Option<R>>, Condvar)> = Arc::new((Mutex::new(None), Condvar::new()));
    let theirs = done.clone();
    JOBS.lock().unwrap_or_else(PoisonError::into_inner).push_back(Box::new(move || {
        let out = f();
        let (slot, ready) = &*theirs;
        *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(out);
        ready.notify_all();
    }));
    crate::wake();
    let (slot, ready) = &*done;
    let guard = slot.lock().unwrap_or_else(PoisonError::into_inner);
    let (mut guard, _) = ready.wait_timeout_while(guard, PATIENCE, |out| out.is_none()).unwrap_or_else(PoisonError::into_inner);
    guard.take().ok_or_else(|| "the interface was too busy to load the plugin".to_string())
}

/// Runs `f` on the main thread without waiting for it (letting a plugin go, say).
pub fn post(f: impl FnOnce() + Send + 'static) {
    if here() {
        return f();
    }
    JOBS.lock().unwrap_or_else(PoisonError::into_inner).push_back(Box::new(f));
    crate::wake();
}

/// Runs what other threads left for the main thread. Only the main thread calls it.
pub fn pump() {
    loop {
        let Some(job) = JOBS.lock().unwrap_or_else(PoisonError::into_inner).pop_front() else { return };
        job();
    }
}
