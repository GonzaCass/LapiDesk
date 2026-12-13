use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiSignal {
    StateChanged,
    BringToFront,
}

/// Lightweight, GUI-agnostic notifier used by background host, viewer, and updater tasks
/// to push live state updates or window focus requests to the active UI frontend.
#[derive(Clone)]
pub struct UiNotifier {
    inner: Arc<dyn Fn(UiSignal) + Send + Sync>,
}

impl UiNotifier {
    pub fn noop() -> Self {
        Self {
            inner: Arc::new(|_| {}),
        }
    }

    pub fn new(f: impl Fn(UiSignal) + Send + Sync + 'static) -> Self {
        Self { inner: Arc::new(f) }
    }

    pub fn notify(&self) {
        (self.inner)(UiSignal::StateChanged);
    }

    pub fn bring_to_front(&self) {
        (self.inner)(UiSignal::BringToFront);
    }
}
