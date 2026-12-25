//! The one place where the UI meets `vm-core`.
//!
//! `vm-core` (in `backend/`) isn't wired up yet, so [`connect`] has nothing to return and the window
//! opens in its "backend not connected" state. This file is the only one that should name the types
//! in `API_SPEC.md`:
//!
//! * [`connect`] opens the backend and returns a [`Handler`] that forwards each [`Request`].
//! * VM lists and state changes go to the window through [`crate::show_vms`], converted to
//!   [`crate::VmView`]. From another thread, wrap that in `slint::invoke_from_event_loop`.
//! * Usage and serial output have their own [`crate::Feed`] state, so a backend without them can
//!   report `Feed::Unsupported` and the window says so.

use crate::{AppWindow, new_vm::NewVm};

/// Something the user asked for. The strings are [`crate::VmView::id`]s.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    /// Also resumes a paused VM.
    Start(String),
    Pause(String),
    Stop(String),
    Delete(String),
    Create(NewVm),
}

/// Receives requests on the UI thread, so it must not block.
pub type Handler = Box<dyn Fn(&AppWindow, Request)>;

/// Connects to the backend, or returns `None` if there isn't one.
pub fn connect() -> Option<Handler> {
    None
}

#[cfg(test)]
mod tests {
    use vm_core::VmManager;

    #[test]
    fn vm_ui_links_against_vm_core() {
        let dir = std::env::temp_dir().join("miragevm-ui-smoke");
        let manager = VmManager::new(Some(dir.clone())).unwrap();
        let _ = manager.check_kvm();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
