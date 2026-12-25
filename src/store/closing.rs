//! Closing the window and quitting: never with files on their way.

use nsh_core::{
    element::desktop::{current_window, quit},
    prelude::*,
};

use super::Store;

/// What the user asked to close while files moved: it closes when they have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Closing {
    Window,
    /// With Ctrl+Q, or by shutting Windows down.
    App,
}

impl Store {
    /// Whether the window may close at once: not in the middle of a move.
    pub fn may_close(&self) -> bool {
        self.moving.with(Option::is_none) && self.restoring.with(Option::is_none)
    }

    /// The user closed the window during a move: it closes when the move ends.
    pub fn close_when_done(&self) {
        self.close_later(Closing::Window);
    }

    /// The user asked the app to quit, or the system is shutting down: at
    /// once, or when the files have moved.
    pub fn quit_when_done(&self) {
        if untracked(|| self.may_close()) {
            quit();
        } else {
            self.close_later(Closing::App);
        }
    }

    fn close_later(&self, what: Closing) {
        // Quitting closes the window too, so it stays asked for.
        if self.closing.get() != Some(Closing::App) {
            self.closing.replace(Some(what));
        }
        self.say("Dupe closes as soon as the files have moved.");
    }

    pub(super) fn close_if_asked(&self) {
        match self.closing.replace(None) {
            Some(Closing::App) => quit(),
            Some(Closing::Window) => {
                if let Some(window) = self.window.get() {
                    window.close();
                }
            }
            None => {}
        }
    }

    /// What is left to do as the app ends: settings changed a moment ago are written.
    pub fn before_quit(&self) -> impl Future<Output = ()> + use<> {
        self.stop_scan();
        self.saved()
    }

    /// Tells the store its window, from a component in it.
    pub fn in_this_window(&self) {
        self.window.replace(Some(current_window()));
    }
}
