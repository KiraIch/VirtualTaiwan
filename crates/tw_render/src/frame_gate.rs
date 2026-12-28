//! Lets long background work give the frame back in browsers, where tasks share the main thread.

/// Where the page shares its thread with tasks: resumes in the next frame once this frame's share is used up.
/// With worker threads there is nothing to wait for.
#[cfg(not(target_arch = "wasm32"))]
pub async fn next_frame() {}

#[cfg(target_arch = "wasm32")]
pub use web::{hurry, next_frame, release};

#[cfg(target_arch = "wasm32")]
mod web {
    use std::cell::{Cell, RefCell};
    use std::future::poll_fn;
    use std::task::{Poll, Waker};
    use std::time::Duration;

    use bevy::platform::time::Instant;

    /// Background work per frame; a step that has begun may exceed it.
    const SLICE: Duration = Duration::from_millis(4);
    /// While the picture is dark nobody misses frames: the new place gets nearly all of the time.
    const DARK_SLICE: Duration = Duration::from_millis(60);

    thread_local! {
        static WAITING: RefCell<Vec<Waker>> = const { RefCell::new(Vec::new()) };
        /// When background work began in the current frame.
        static BEGAN: Cell<Option<Instant>> = const { Cell::new(None) };
        static SHARE: Cell<Duration> = const { Cell::new(SLICE) };
    }

    pub async fn next_frame() {
        if BEGAN.get().is_some_and(|t| t.elapsed() < SHARE.get()) {
            return;
        }
        let mut waited = false;
        poll_fn(|cx| {
            if std::mem::replace(&mut waited, true) {
                if BEGAN.get().is_none() {
                    BEGAN.set(Some(Instant::now()));
                }
                return Poll::Ready(());
            }
            WAITING.with_borrow_mut(|w| w.push(cx.waker().clone()));
            Poll::Pending
        })
        .await;
    }

    pub fn hurry(dark: bool) {
        SHARE.set(if dark { DARK_SLICE } else { SLICE });
    }

    /// Runs once per frame and wakes everything that paused.
    pub fn release() {
        BEGAN.set(None);
        for w in WAITING.take() {
            w.wake();
        }
    }
}
