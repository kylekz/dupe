//! Runs the Rust application directly on the machine's native backend.

#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[cfg(target_os = "linux")]
use nsh_platform_linux as platform;
#[cfg(target_os = "macos")]
use nsh_platform_macos as platform;
#[cfg(target_os = "windows")]
use nsh_platform_windows as platform;

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn main() -> impl std::process::Termination {
    env_logger::init();
    let mut root = platform::Root::of::<dupe::App>().app_id("dev.dupe.app");
    match nsh_base::tokens_of(Some(dupe::THEME)) {
        Ok(tokens) => root = root.tokens(tokens),
        Err(error) => log::error!("theme.json: {error}"),
    }
    platform::run_app(
        platform::AppSource::Rust(root),
        platform::AppOptions {
            title: "Dupe".to_owned(),
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            app_id: "dev.dupe.app".to_owned(),
            size: (1440, 1000),
            // A second start brings the window forward. Two in development, to test with.
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            single_instance: !cfg!(debug_assertions),
            ..Default::default()
        },
    )
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
compile_error!("Dupe runs on Windows, macOS and Linux.");
