//! The app as a user goes through it, headless, on the demo's sample data.

use std::{path::PathBuf, sync::Once, time::Duration};

use dupe::format;
use nsh_core::{
    element::Root,
    platform::{Idiom, Os},
    prelude::*,
};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

/// The folder of the sample: `~/Pictures`, or `C:\Users\Ada\Pictures`.
fn pictures() -> PathBuf {
    let home = std::env::home_dir().expect("there is a home folder");
    home.join("Pictures")
}

/// Its trash folder, as the app writes it on this system.
fn trash() -> String {
    format::path(&pictures().join("!trash"))
}

/// The button that starts the scan.
fn scan() -> String {
    format!("role:button[Scan {}]", format::short(&pictures()))
}

fn start() -> Headless {
    static DEMO: Once = Once::new();
    // Before any app starts, and never changed after.
    DEMO.call_once(|| unsafe { std::env::set_var("DUPE_DEMO", "start") });
    let tokens = nsh_base::tokens_of(Some(dupe::THEME)).expect("theme.json parses");
    let root = Root::of::<dupe::App>().tokens(tokens);
    let mut config = EngineConfig::new(root);
    config.environment.os = Os::Windows;
    config.environment.idiom = Idiom::Desktop;
    let mut app = Headless::start(config).expect("the app starts");
    app.set_viewport(size(px(960.0), px(640.0))).unwrap();
    // It is on once the folder has been looked at.
    app.wait_until("Scan on", Duration::from_secs(10), |s| {
        s.enabled(&scan()) == Ok(true)
    })
    .unwrap();
    app
}

/// Scans the sample folder and waits for its review.
fn review() -> Headless {
    let mut app = start();
    app.press(&scan()).unwrap();
    app.wait_for_within("Move 10 files", Duration::from_secs(20))
        .unwrap();
    app
}

#[test]
fn a_scan_shows_itself_and_opens_its_review() {
    let mut app = start();
    app.press(&scan()).unwrap();
    app.wait_for("Stop scan").unwrap();
    app.wait_for_within("8 groups found in 11,380 files", Duration::from_secs(20))
        .unwrap();
    app.wait_for("157 MB").unwrap();
    assert!(app.shows("1 group needs your pick and will stay where it is."));
}

#[test]
fn a_stopped_scan_goes_back_to_the_start_and_stays_there() {
    let mut app = start();
    app.press(&scan()).unwrap();
    app.press("Stop scan").unwrap();
    app.wait_for(&scan()).unwrap();
    app.wait(Duration::from_secs(6)).unwrap();
    assert!(!app.shows("Stop scan"));
    assert!(!app.shows("8 groups found in 11,380 files"));
}

#[test]
fn files_move_come_back_and_move_again() {
    let mut app = review();
    app.press("Move 10 files").unwrap();
    app.wait_for(&format!("10 files moved to {}", trash()))
        .unwrap();
    assert!(!app.shows("Move 10 files"));
    app.press("Undo").unwrap();
    app.wait_for("Move 10 files").unwrap();
    app.press("Move 10 files").unwrap();
    app.wait_for("Open trash folder").unwrap();

    app.press("Open trash folder").unwrap();
    app.wait_for("10 files in the trash folder").unwrap();
    app.press("Restore all 10").unwrap();
    app.wait_for("0 files in the trash folder").unwrap();
    app.press("All groups").unwrap();
    app.wait_for("Move 10 files").unwrap();
}

#[test]
fn the_trash_place_changes_from_the_footer_and_refuses_a_bad_name() {
    let mut app = review();
    app.press("Change…").unwrap();
    app.press("Next to each file").unwrap();
    app.wait_for("in 10 duplicates, going to !trash next to each file")
        .unwrap();
    app.clear("label:Folder name").unwrap();
    app.type_text("label:Folder name", "a:b").unwrap();
    app.wait_for("A folder name can’t hold :").unwrap();
    assert!(app.shows("in 10 duplicates, going to a next to each file"));
    app.press("Done").unwrap();
}

#[test]
fn shortcuts_do_what_the_buttons_do() {
    let mut app = start();
    app.press_key("mod+t").unwrap();
    app.wait_for("Trash folder").unwrap();
    app.wait_for("0 files in the trash folder").unwrap();
    app.back().unwrap();
    app.wait_for(&scan()).unwrap();
    app.press_key("mod+enter").unwrap();
    app.wait_for_within("Move 10 files", Duration::from_secs(20))
        .unwrap();
    app.press_key("mod+enter").unwrap();
    app.wait_for("Undo").unwrap();
    app.press_key("mod+z").unwrap();
    app.wait_for("Move 10 files").unwrap();
}

#[test]
fn ctrl_enter_works_from_the_field_with_the_folders_name() {
    let mut app = start();
    app.type_text("label:Folder name", "s").unwrap();
    app.press_key("mod+enter").unwrap();
    app.wait_for_within("Move 10 files", Duration::from_secs(20))
        .unwrap();
    app.press("Change…").unwrap();
    // Not a name yet: nothing goes to the last one that was.
    app.type_text("label:Folder name", ":").unwrap();
    app.wait_for("A folder name can’t hold :").unwrap();
    app.press_key("mod+enter").unwrap();
    app.wait(Duration::from_millis(500)).unwrap();
    assert!(app.shows("Move 10 files"));
    app.clear("label:Folder name").unwrap();
    app.type_text("label:Folder name", "copies").unwrap();
    app.press_key("mod+enter").unwrap();
    let copies = format::path(&pictures().join("copies"));
    app.wait_for(&format!("10 files moved to {copies}"))
        .unwrap();
}

#[test]
fn a_dropped_folder_starts_a_new_scan_and_the_old_review_is_a_step_back() {
    let mut app = review();
    // `/tmp` as `file:///tmp`, `C:\Temp` as `file:///C:/Temp`.
    let folder = std::env::temp_dir().to_string_lossy().replace('\\', "/");
    let uri = format!("file:///{}", folder.trim_start_matches('/'));
    app.drop_files("157 MB", vec![uri]).unwrap();
    app.wait_for("Scanning only reads. You choose what moves afterwards.")
        .unwrap();
    assert!(!app.shows(&format!("Scan {}", format::short(&pictures()))));
    app.press("All groups").unwrap();
    app.wait_for(&format!("in 10 duplicates, going to {}", trash()))
        .unwrap();
}
