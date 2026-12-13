//! One place for the little state the app keeps while it runs.
//!
//! Everything is owned by the UI thread, so a thread-local is the honest model
//! here: no locks, no cross-thread surprises.

use std::cell::RefCell;
use std::collections::VecDeque;

use windows::Win32::Foundation::HWND;

use crate::storage::{HistoryEntry, Settings};

pub struct AppState {
    pub controller: HWND,
    pub settings: Settings,
    pub history: VecDeque<HistoryEntry>,
    /// Last capture, kept so the panel can offer "copy again".
    pub last_copied_at: Option<i64>,
}

thread_local! {
    static STATE: RefCell<Option<AppState>> = const { RefCell::new(None) };
}

pub fn init(controller: HWND, settings: Settings, history: VecDeque<HistoryEntry>) {
    STATE.with(|s| {
        *s.borrow_mut() = Some(AppState {
            controller,
            settings,
            history,
            last_copied_at: None,
        });
    });
}

pub fn with<R>(f: impl FnOnce(&mut AppState) -> R) -> R {
    STATE.with(|s| {
        let mut guard = s.borrow_mut();
        let state = guard.as_mut().expect("app state initialised");
        f(state)
    })
}
