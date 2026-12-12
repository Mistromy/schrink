//! The steps of one encode and how long each took, for the timing tooltip. Codecs record
//! their steps on the calling thread; the worker clears the list before an encode and takes
//! it afterwards.
use std::{
    cell::RefCell,
    time::{Duration, Instant},
};

thread_local! {
    static STEPS: RefCell<Vec<(String, Duration)>> = const { RefCell::new(Vec::new()) };
}

/// Runs `f` and records how long it took under `name`.
pub fn step<T>(name: impl Into<String>, f: impl FnOnce() -> T) -> T {
    let started = Instant::now();
    let out = f();
    record(name, started.elapsed());
    out
}

/// Records a step that was timed by the caller (when its name depends on the result).
pub fn record(name: impl Into<String>, time: Duration) {
    STEPS.with(|s| s.borrow_mut().push((name.into(), time)));
}

/// Forgets the steps recorded so far on this thread.
pub fn clear() {
    STEPS.with(|s| s.borrow_mut().clear());
}

/// The steps recorded on this thread since `clear`, in order.
pub fn take() -> Vec<(String, Duration)> {
    STEPS.with(|s| std::mem::take(&mut *s.borrow_mut()))
}
