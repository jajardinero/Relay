//! System shortcut capture where Relay has no way to do it yet.
//!
//! On macOS, taking Cmd+Tab or Cmd+Space from the system needs a Quartz event tap and the
//! Accessibility permission, so those shortcuts stay with macOS. Every other key still goes to
//! the remote computer.

pub struct ShortcutInhibitor;

impl ShortcutInhibitor {
    pub fn new<W>(_window: &W) -> Option<Self> {
        None
    }

    pub fn set(&mut self, _capture: bool) {}
}
