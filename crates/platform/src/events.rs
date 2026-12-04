//! Actions requested by native UI (tray menu, global hotkey) and consumed by the
//! UI layer on GPUI's main thread.
//!
//! Native callbacks run on the main thread on macOS but on helper threads on
//! Windows, and GPUI owns its own event loop, so we never touch application
//! state from a native callback. Callbacks append to this queue and wake the
//! waiting consumer; the UI awaits [`next_event`] from a foreground task, so the
//! GPUI event loop wakes as soon as an event arrives instead of polling.

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Mutex, MutexGuard};
use std::task::{Context, Poll, Waker};

use tracing::warn;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlatformEvent {
    /// The global hotkey was pressed: turn click-through off so the user can
    /// interact with the window again.
    RestoreInteraction,
    /// Tray asked for the main window.
    ShowMainWindow,
    /// Tray asked to hide the main window.
    HideMainWindow,
    /// Tray asked to flip the floating window between shown and hidden.
    ToggleMainWindow,
    /// Tray asked to flip always-on-top.
    ToggleAlwaysOnTop,
    /// Tray asked to flip click-through.
    TogglePassthrough,
    /// Tray asked to flip the drag lock.
    ToggleLocked,
    /// Tray asked to check for updates.
    CheckForUpdates,
    /// Tray asked for the settings window.
    OpenSettings,
    /// Tray asked to add a stock: the floating window has no buttons left.
    OpenSearch,
    /// Tray asked to quit the application.
    Quit,
}

struct Queue {
    events: VecDeque<PlatformEvent>,
    /// The single foreground consumer. Native callbacks only wake it; they never
    /// run application code themselves.
    waker: Option<Waker>,
}

static QUEUE: Mutex<Queue> = Mutex::new(Queue {
    events: VecDeque::new(),
    waker: None,
});

fn queue() -> MutexGuard<'static, Queue> {
    match QUEUE.lock() {
        Ok(queue) => queue,
        Err(poisoned) => {
            // A panic in the consumer must not silently drop UI actions.
            warn!("platform event queue was poisoned; recovered");
            poisoned.into_inner()
        }
    }
}

/// Queues a semantic platform event and wakes the UI.
///
/// Safe to call from any thread, including AppKit menu actions, Carbon hotkey
/// handlers and Win32 message threads.
pub fn push(event: PlatformEvent) {
    let waker = {
        let mut queue = queue();
        queue.events.push_back(event);
        queue.waker.take()
    };
    if let Some(waker) = waker {
        waker.wake();
    }
}

/// Resolves with the next queued event, waking the caller when one is pushed.
///
/// The application must have exactly one consumer (the foreground task started
/// by `PanBanApp`). Polling is never needed: a push always wakes the pending
/// future, which schedules the GPUI task on the main thread.
pub fn next_event() -> NextEvent {
    NextEvent
}

pub struct NextEvent;

impl Future for NextEvent {
    type Output = PlatformEvent;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut queue = queue();
        if let Some(event) = queue.events.pop_front() {
            return Poll::Ready(event);
        }
        // Register before releasing the lock: `push` takes the same lock, so an
        // event pushed after this point is guaranteed to see this waker.
        queue.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

#[cfg(test)]
mod tests {
    use std::pin::Pin;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::task::{Context, Poll, Wake, Waker};

    use super::{NextEvent, PlatformEvent, next_event, push};

    struct Woken(AtomicBool);

    impl Wake for Woken {
        fn wake(self: Arc<Self>) {
            self.0.store(true, Ordering::SeqCst);
        }

        fn wake_by_ref(self: &Arc<Self>) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    fn poll(next: &mut Pin<Box<NextEvent>>, waker: &Waker) -> Poll<PlatformEvent> {
        next.as_mut().poll(&mut Context::from_waker(waker))
    }

    #[test]
    fn events_keep_order_and_wake_a_waiting_consumer() {
        let woken = Arc::new(Woken(AtomicBool::new(false)));
        let waker = Waker::from(woken.clone());
        let mut next = Box::pin(next_event());

        push(PlatformEvent::ShowMainWindow);
        push(PlatformEvent::HideMainWindow);
        assert_eq!(
            poll(&mut next, &waker),
            Poll::Ready(PlatformEvent::ShowMainWindow)
        );
        assert_eq!(
            poll(&mut next, &waker),
            Poll::Ready(PlatformEvent::HideMainWindow)
        );

        // Nothing queued: the consumer parks and is woken by the next push,
        // including one made from another thread.
        assert!(poll(&mut next, &waker).is_pending());
        assert!(!woken.0.load(Ordering::SeqCst));
        let producer = std::thread::spawn(|| push(PlatformEvent::Quit));
        producer.join().expect("producer thread should not panic");
        assert!(woken.0.load(Ordering::SeqCst));
        assert_eq!(poll(&mut next, &waker), Poll::Ready(PlatformEvent::Quit));

        // Concurrent producers are serialised by the queue's lock.
        let mut handles = Vec::new();
        for _ in 0..4 {
            handles.push(std::thread::spawn(|| {
                push(PlatformEvent::RestoreInteraction)
            }));
        }
        for handle in handles {
            handle.join().expect("producer thread should not panic");
        }
        for _ in 0..4 {
            assert_eq!(
                poll(&mut next, &waker),
                Poll::Ready(PlatformEvent::RestoreInteraction)
            );
        }
        assert!(poll(&mut next, &waker).is_pending());
    }
}
