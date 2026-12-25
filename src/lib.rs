//! The app: its window, its state and its screens. The engine is `dupe_core`.

mod app;
#[cfg(debug_assertions)]
pub mod demo;
pub mod format;
mod pages;
pub mod store;
pub mod ui;

use nsh_core::prelude::*;

pub use app::App;

/// The app's colors and radii (`nsh.json` names the same file).
pub const THEME: &str = include_str!("../theme.json");

/// The app's UI set, which `nsh run` and `nsh package` read.
#[native_module("dupe/native")]
fn native(registry: &mut Registry) {
    registry.register::<App>();
}
