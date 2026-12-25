//! Setting up a scan and watching it, headless, on the demo's sample folder
//! (which has duplicates) and on real folders (which have none), on a
//! computer without ffmpeg.

use std::{path::Path, sync::Once, time::Duration};

use nsh_core::{
    element::Root,
    platform::{Idiom, Os},
    prelude::*,
};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

const SCAN: &str = "role:button[/^Scan /]";
const SOON: Duration = Duration::from_secs(10);

fn start() -> Headless {
    static DEMO: Once = Once::new();
    // Before any app starts, and never changed after.
    DEMO.call_once(|| unsafe { std::env::set_var("DUPE_DEMO", "start,no-ffmpeg") });
    let tokens = nsh_base::tokens_of(Some(dupe::THEME)).expect("theme.json parses");
    let root = Root::of::<dupe::App>().tokens(tokens);
    let mut config = EngineConfig::new(root);
    config.environment.os = Os::Windows;
    config.environment.idiom = Idiom::Desktop;
    let mut app = Headless::start(config).expect("the app starts");
    app.set_viewport(size(px(960.0), px(640.0))).unwrap();
    wait_until_ready(&mut app);
    app
}

fn wait_until_ready(app: &mut Headless) {
    app.wait_until("Scan on", SOON, |s| s.enabled(SCAN) == Ok(true))
        .unwrap();
}

fn wait_until_blocked(app: &mut Headless) {
    app.wait_until("Scan off", SOON, |s| s.enabled(SCAN) == Ok(false))
        .unwrap();
}

/// Chooses `folder` in the system's dialog.
fn choose(app: &mut Headless, folder: &Path) {
    app.on_open_dialog(vec![folder.to_owned()]).unwrap();
    app.press("role:button[Choose folder…]").unwrap();
    let name = folder.file_name().unwrap().to_string_lossy().into_owned();
    app.wait_for(&format!("role:button[/^Scan .*{name}$/]"))
        .unwrap();
}

#[test]
fn a_folder_that_is_not_there_is_explained_until_it_is() {
    let parent = tempfile::tempdir().unwrap();
    let folder = parent.path().join("Holiday");
    let mut app = start();
    choose(&mut app, &folder);
    app.wait_for("text:/^This folder isn’t there/").unwrap();
    app.wait_for("First choose a folder that can be read.")
        .unwrap();
    assert_eq!(app.screen().enabled(SCAN), Ok(false));
    // The key does no more than the button.
    app.press_key("mod+enter").unwrap();
    assert!(!app.shows("Stop scan"));

    // Its drive is plugged in.
    std::fs::create_dir(&folder).unwrap();
    wait_until_ready(&mut app);
    assert!(!app.shows("First choose a folder that can be read."));
}

#[test]
fn a_file_is_not_a_folder() {
    let parent = tempfile::tempdir().unwrap();
    let file = parent.path().join("beach.jpg");
    std::fs::write(&file, b"x").unwrap();
    let mut app = start();
    choose(&mut app, &file);
    app.wait_for("text:/^This is a file, not a folder/")
        .unwrap();
    assert_eq!(app.screen().enabled(SCAN), Ok(false));
}

#[test]
fn a_scan_needs_something_to_look_for() {
    let mut app = start();
    app.press("role:checkbox[Photos]").unwrap();
    assert_eq!(app.screen().enabled(SCAN), Ok(true));
    app.press("role:checkbox[Videos]").unwrap();
    wait_until_blocked(&mut app);
    app.wait_for("First choose photos, videos or both.")
        .unwrap();
    app.press("role:checkbox[Videos]").unwrap();
    wait_until_ready(&mut app);
}

#[test]
fn a_bad_trash_place_is_explained_and_blocks_the_scan() {
    let mut app = start();
    app.clear("label:Folder name").unwrap();
    app.wait_for("Type a folder name.").unwrap();
    wait_until_blocked(&mut app);
    app.type_text("label:Folder name", "to go?").unwrap();
    app.wait_for("A folder name can’t hold ?").unwrap();
    // The settings keep what could still be a name.
    let home = std::env::home_dir().unwrap();
    assert!(app.shows(&dupe::format::path(&home.join("Pictures").join("to go"))));
    app.clear("label:Folder name").unwrap();
    app.type_text("label:Folder name", "doubles").unwrap();
    wait_until_ready(&mut app);

    // A folder that holds the scanned one.
    app.press("Another folder").unwrap();
    app.wait_for("text:/Dupe trash/").unwrap();
    app.on_open_dialog(vec![std::env::home_dir().unwrap()])
        .unwrap();
    app.press("role:button[Choose folder…] >> nth=1").unwrap();
    app.wait_for("text:/^The trash folder holds the folder/")
        .unwrap();
    wait_until_blocked(&mut app);
    // The name typed before is still there for the other places.
    app.press("In the scanned folder").unwrap();
    wait_until_ready(&mut app);
    assert_eq!(
        app.screen().input_text("label:Folder name"),
        Ok(Some("doubles"))
    );
}

#[test]
fn ffmpeg_is_asked_for_only_where_it_would_help() {
    let line = "text:/winget install ffmpeg/";
    let mut app = start();
    app.wait_for(line).unwrap();
    app.press("Identical files").unwrap();
    app.wait_for_gone(line, SOON).unwrap();
    app.press("Resized or re-saved too").unwrap();
    app.wait_for(line).unwrap();
    app.press("role:checkbox[Videos]").unwrap();
    app.wait_for_gone(line, SOON).unwrap();
}

#[test]
fn a_scan_shows_what_it_does_and_what_it_skipped() {
    let mut app = start();
    app.press(SCAN).unwrap();
    app.wait_for("Looking for photos and videos").unwrap();
    app.wait_for("No groups yet").unwrap();
    assert!(
        app.shows("The review opens by itself when the scan ends. Nothing moves until you say so.")
    );
    app.wait_for("Needs ffmpeg").unwrap();
    app.wait_for_within("text:/^Reading .* of 11,380 files$/", SOON)
        .unwrap();
    app.wait_for_within("2 files couldn’t be opened and were skipped", SOON)
        .unwrap();
    app.press("Show").unwrap();
    app.wait_for("Skipped files").unwrap();
    app.wait_for("2 files couldn’t be opened").unwrap();
    let file = Path::new("Drone").join("DJI_0044.mov");
    app.wait_for(&format!("text:{}", file.display())).unwrap();
    app.press("role:button[Close]").unwrap();
    app.wait_for_gone("Skipped files", SOON).unwrap();
    app.wait_for_within("1 group so far", SOON).unwrap();
    app.wait_for("DSC_0192.jpg").unwrap();
    app.press("Stop scan").unwrap();
    wait_until_ready(&mut app);
}

#[test]
fn only_the_steps_of_this_scan_are_listed() {
    let mut app = start();
    app.press("Identical files").unwrap();
    app.press(SCAN).unwrap();
    app.wait_for("Match identical files").unwrap();
    assert!(!app.shows("Match pictures by how they look"));
    assert!(!app.shows("Match videos by sampled frames"));
}

#[test]
fn a_scan_that_finds_nothing_says_so_and_offers_another_folder() {
    let folder = tempfile::tempdir().unwrap();
    let mut app = start();
    choose(&mut app, folder.path());
    wait_until_ready(&mut app);
    app.press(SCAN).unwrap();
    app.wait_for_within("No duplicates found", SOON).unwrap();
    app.wait_for("text:/^Dupe compared 214 files in .*no two are copies of each other.$/")
        .unwrap();
    assert!(!app.shows("Stop scan"));
    app.press("Change what to look for").unwrap();
    wait_until_ready(&mut app);
    // There is no review to go back to.
    assert!(!app.shows("All groups"));

    app.press(SCAN).unwrap();
    app.wait_for_within("No duplicates found", SOON).unwrap();
    let other = tempfile::tempdir().unwrap();
    app.on_open_dialog(vec![other.path().to_owned()]).unwrap();
    app.press("Choose another folder…").unwrap();
    wait_until_ready(&mut app);
    // Escape leaves the page as well.
    app.press(SCAN).unwrap();
    app.wait_for_within("No duplicates found", SOON).unwrap();
    app.press_key("escape").unwrap();
    wait_until_ready(&mut app);
}

#[test]
fn a_folder_that_goes_away_during_the_scan_is_not_called_clean() {
    let parent = tempfile::tempdir().unwrap();
    let folder = parent.path().join("Card");
    std::fs::create_dir(&folder).unwrap();
    let mut app = start();
    choose(&mut app, &folder);
    wait_until_ready(&mut app);
    app.press(SCAN).unwrap();
    app.wait_for("Stop scan").unwrap();
    std::fs::remove_dir(&folder).unwrap();
    app.wait_for_within(
        "text:/^The scan stopped: .*Card can’t be read any more.$/",
        SOON,
    )
    .unwrap();
    app.wait_for("text:/^This folder isn’t there/").unwrap();
    assert!(!app.shows("No duplicates found"));
}

#[test]
fn the_folder_box_shows_that_a_drop_is_taken() {
    let mut app = start();
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().to_string_lossy().replace('\\', "/");
    let uri = format!("file:///{}", path.trim_start_matches('/'));
    app.drop_files("Which folder has the duplicates?", vec![uri])
        .unwrap();
    let name = folder.path().file_name().unwrap().to_string_lossy();
    app.wait_for(&format!("role:button[/^Scan .*{name}$/]"))
        .unwrap();
    wait_until_ready(&mut app);
}

#[test]
fn with_large_text_the_lists_of_a_scan_stand_under_each_other() {
    let mut app = start();
    app.set_environment("large text", |env| env.font_scale = 1.5)
        .unwrap();
    app.press(SCAN).unwrap();
    app.wait_for_within("DSC_0192.jpg", SOON).unwrap();
    let place = |app: &Headless, text: &str| {
        let layout = app.screen().layout(&format!("text:{text}"));
        layout.unwrap().expect("it is laid out").bounds
    };
    let group = place(&app, "DSC_0192.jpg");
    let progress = place(&app, "Progress");
    assert!(progress.top() >= group.bottom());
    app.set_environment("text as usual", |env| env.font_scale = 1.0)
        .unwrap();
    assert!(place(&app, "Progress").left() > place(&app, "DSC_0192.jpg").left());
}
