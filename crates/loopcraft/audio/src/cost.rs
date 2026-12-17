//! Counts of the work a block should not have to do, for the tests to read: how often filter
//! coefficients were worked out, and how many frames went through an effect. A test cannot hold a
//! clock to the audio thread, but it can say that a song which stands still works nothing out
//! twice and that an effect asleep is handed no frame. Outside the tests nothing is counted and
//! the calls compile to nothing.

#[cfg(test)]
use std::cell::Cell;

#[cfg(test)]
thread_local! {
    /// Per test thread, so tests running side by side do not count each other's work.
    static COEFFICIENTS: Cell<u64> = const { Cell::new(0) };
    static EFFECT_FRAMES: Cell<u64> = const { Cell::new(0) };
    static NO_REST: Cell<bool> = const { Cell::new(false) };
}

/// A set of filter coefficients was worked out (or `made` says it was not).
#[inline]
pub(crate) fn coefficients(made: bool) {
    #[cfg(test)]
    COEFFICIENTS.with(|n| n.set(n.get() + u64::from(made)));
    #[cfg(not(test))]
    let _ = made;
}

/// An effect was handed `frames` frames to process.
#[inline]
pub(crate) fn effect_frames(frames: usize) {
    #[cfg(test)]
    EFFECT_FRAMES.with(|n| n.set(n.get() + frames as u64));
    #[cfg(not(test))]
    let _ = frames;
}

/// Whether an effect at rest may be passed by (`crate::fx`): always, but for a test that hears
/// what it would have done had it run.
#[inline]
pub(crate) fn may_rest() -> bool {
    #[cfg(test)]
    return !NO_REST.with(Cell::get);
    #[cfg(not(test))]
    true
}

/// Has this thread's effects run every block from here on (`true`), or rest again.
#[cfg(test)]
pub(crate) fn no_rest(on: bool) {
    NO_REST.with(|off| off.set(on));
}

/// What this thread has counted so far: (sets of coefficients, frames through effects).
#[cfg(test)]
pub(crate) fn counted() -> (u64, u64) {
    (COEFFICIENTS.with(Cell::get), EFFECT_FRAMES.with(Cell::get))
}
