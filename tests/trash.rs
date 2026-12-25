//! The trash folder's page, headless, on the demo's sample data.

use std::sync::{Mutex, PoisonError};

use nsh_core::{
    element::Root,
    platform::{Idiom, Os},
    prelude::*,
};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

/// The app with the sample's ten files in the trash folder.
fn start() -> Headless {
    open("trash")
}

/// The same as the demo `sample` has it.
fn open(sample: &str) -> Headless {
    static STARTING: Mutex<()> = Mutex::new(());
    let tokens = nsh_base::tokens_of(Some(dupe::THEME)).expect("theme.json parses");
    let mut config = EngineConfig::new(Root::of::<dupe::App>().tokens(tokens));
    config.environment.os = Os::Windows;
    config.environment.idiom = Idiom::Desktop;
    config.environment.file_requests = true;
    let one = STARTING.lock().unwrap_or_else(PoisonError::into_inner);
    // The app reads it as it starts, and one app starts at a time.
    unsafe { std::env::set_var("DUPE_DEMO", sample) };
    let mut app = Headless::start(config).expect("the app starts");
    app.wait_for("Trash folder").unwrap();
    drop(one);
    app.set_viewport(size(px(1440.0), px(1000.0))).unwrap();
    app.wait_for("10 files in the trash folder").unwrap();
    app.wait_for("clip_0031 (1).mov").unwrap();
    app
}

#[test]
fn every_file_says_where_it_was_and_what_stayed() {
    let app = start();
    // `~/Pictures`, or `C:\Users\Ada\Pictures`.
    let pictures = std::env::home_dir().unwrap().join("Pictures");
    let trash = dupe::format::path(&pictures.join("!trash"));
    let from = format!("from {}", dupe::format::path(&pictures));
    for text in [
        &*trash,
        &from,
        "157 MB",
        if cfg!(windows) {
            "These still take up space until you empty this folder and the Recycle Bin."
        } else {
            "These still take up space until you empty this folder and the system’s trash."
        },
        "IMG_4410 - Copy.jpg",
        "Iceland 2023",
        // The kept copy under its new name, and with its folder when it has
        // the same name as the one that went.
        "IMG_4410.HEIC",
        "tokyo-night.jpg in Downloads",
        "24.0 MB",
    ] {
        assert!(app.shows(text), "{text}");
    }
    assert!(app.screen().matches("text:/^Moved today at /").unwrap());
    assert_eq!(app.screen().count("text:Restore").unwrap(), 10);
}

#[test]
fn one_file_goes_back_and_the_page_says_where() {
    let mut app = start();
    app.press("Restore DSC_0192 (1).jpg to Iceland 2023")
        .unwrap();
    app.wait_for("DSC_0192 (1).jpg is back in Iceland 2023")
        .unwrap();
    app.wait_for("9 files in the trash folder").unwrap();
    assert!(!app.shows("DSC_0192 (1).jpg"));
    assert!(app.shows("Restore all 9"));
    app.press("Restore tokyo-night.jpg to Shared").unwrap();
    app.wait_for("tokyo-night.jpg is back in Shared").unwrap();
    assert!(!app.shows("DSC_0192 (1).jpg is back in Iceland 2023"));
}

#[test]
fn everything_goes_back_at_once() {
    let mut app = start();
    app.press("Restore all 10").unwrap();
    app.wait_for("Everything is back where it came from.")
        .unwrap();
    app.wait_for("0 files in the trash folder").unwrap();
    assert!(!app.screen().enabled("role:button[Restore all]").unwrap());
    // The review offers the files again.
    app.press("All groups").unwrap();
    app.wait_for("Move 10 files").unwrap();
}

/// Emptying asks first, then hands every file to the system. On Windows the
/// shell does that and not nsh: `src/store/recycle.rs` has its own tests.
#[test]
#[cfg(not(windows))]
fn emptying_asks_and_then_sends_every_file() {
    use std::time::Duration;

    use nsh_core::file_dialog::FileRequest;
    use nsh_testing::DialogAnswer;

    let mut app = start();
    // The answer when a test says nothing is Cancel.
    app.press("text:/^Empty into/").unwrap();
    app.wait(Duration::from_millis(200)).unwrap();
    assert!(app.screen().file_requests().is_empty());
    assert!(app.shows("10 files in the trash folder"));

    app.on_dialog(|dialog| {
        assert_eq!(
            dialog.title.as_deref(),
            Some("Send 10 files to the system trash?")
        );
        DialogAnswer::Press("Empty trash folder".into())
    });
    app.press("text:/^Empty into/").unwrap();
    app.wait_for("0 files in the trash folder").unwrap();
    assert!(app.shows("The trash folder is empty"));
    let sent = app.screen().file_requests().iter();
    let sent = sent.filter(|r| matches!(r, FileRequest::MoveToTrash(_)));
    assert_eq!(sent.count(), 10);
}

#[test]
fn the_keyboard_restores_one_file_after_another() {
    let mut app = start();
    for _ in 0..3 {
        app.press_key("tab").unwrap();
    }
    for left in [9, 8, 7] {
        app.press_key("space").unwrap();
        app.wait_for(&format!("{left} files in the trash folder"))
            .unwrap();
    }
    assert!(app.shows("DSC_0192 (1).jpg is back in Iceland 2023"));
}

/// A folder can be deleted on purpose. What was moved from it is then listed
/// as missing until the user says that nobody misses it.
#[test]
fn a_folder_that_is_gone_for_good_can_be_forgotten() {
    use nsh_testing::DialogAnswer;

    let mut app = open("trash,unlisted");
    let laptop = std::env::home_dir().unwrap();
    let laptop = dupe::format::path(&laptop.join("Pictures").join("Old laptop"));
    let missing = format!("214 moved files are not listed, because {laptop} isn’t there now.");
    let missing = format!("{missing} Connect its drive, or put the folder back.");
    let forget = format!("Forget 214 moved files of {laptop}");
    app.wait_for(&missing).unwrap();
    // The answer when a test says nothing is Cancel.
    app.press(&forget).unwrap();
    app.wait(std::time::Duration::from_millis(200)).unwrap();
    assert!(app.shows(&missing));

    app.on_dialog(|dialog| {
        assert_eq!(dialog.title.as_deref(), Some("Forget 214 moved files?"));
        let says = dialog.message.as_deref().unwrap_or_default();
        assert!(says.contains("are not touched"), "{says}");
        assert!(says.contains("will no longer list them"), "{says}");
        DialogAnswer::Press("Forget".into())
    });
    app.press(&forget).unwrap();
    app.wait_for_gone(&missing, std::time::Duration::from_secs(5))
        .unwrap();
    // The others stay, and so do the files that are here.
    assert_eq!(
        app.screen().count("label:/^Forget 1 moved file/").unwrap(),
        1
    );
    assert!(app.shows("10 files in the trash folder"));
}
