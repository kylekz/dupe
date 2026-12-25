//! The review's page, headless, on the demo's sample data.

use std::{
    path::Path,
    sync::{Mutex, PoisonError},
    time::Duration,
};

use dupe::format;
use nsh_core::{
    element::Root,
    platform::{Idiom, Os},
    prelude::*,
};
use nsh_engine::EngineConfig;
use nsh_testing::{DragOptions, Headless};

/// A review of the demo `sample`, in a window `width` by `height`.
fn open(sample: &str, width: f32, height: f32) -> Headless {
    static STARTING: Mutex<()> = Mutex::new(());
    let tokens = nsh_base::tokens_of(Some(dupe::THEME)).expect("theme.json parses");
    let mut config = EngineConfig::new(Root::of::<dupe::App>().tokens(tokens));
    config.environment.os = Os::Windows;
    config.environment.idiom = Idiom::Desktop;
    let one = STARTING.lock().unwrap_or_else(PoisonError::into_inner);
    // The app reads it as it starts, and one app starts at a time.
    unsafe { std::env::set_var("DUPE_DEMO", sample) };
    let mut app = Headless::start(config).expect("the app starts");
    app.wait_for("Dupe").unwrap();
    drop(one);
    app.set_viewport(size(px(width), px(height))).unwrap();
    app
}

fn review() -> Headless {
    let mut app = open("review", 1440.0, 1000.0);
    app.wait_for("Move 10 files").unwrap();
    app
}

/// The rules as the panel has them, top to bottom, by their switches.
fn rules(app: &Headless) -> Vec<String> {
    let page = app.screen().accessibility(None).unwrap().unwrap();
    let mut rules = Vec::new();
    let mut nodes = vec![&page];
    while let Some(node) = nodes.pop() {
        if node.role == Some(AccessibilityRole::Switch) && node.name != "Tidy the kept name" {
            rules.push(node.name.clone());
        }
        nodes.extend(node.children.iter().rev());
    }
    rules
}

fn count(app: &Headless, selector: &str) -> usize {
    app.screen().count(selector).unwrap()
}

#[test]
fn the_rules_decide_as_the_design_has_them() {
    let app = review();
    assert_eq!(
        rules(&app),
        [
            "Higher resolution",
            "Original metadata",
            "Better format",
            "Larger file",
            "Clean filename",
            "Preferred folder",
            "Older file"
        ]
    );
    assert_eq!(count(&app, "text:Decides 2 groups"), 2);
    assert_eq!(count(&app, "text:Decides 1 group"), 3);
    assert_eq!(count(&app, r"label:/^Keeping /"), 7);
    assert!(app.shows("Becomes IMG_4410.HEIC"));
    let home = std::env::home_dir().unwrap();
    let trash = format::path(&home.join("Pictures").join("!trash"));
    assert!(app.shows(&format!("in 10 duplicates, going to {trash}")));
}

#[test]
fn a_rule_moves_with_its_buttons_and_the_groups_follow() {
    let mut app = review();
    for _ in 0..4 {
        app.press("Move Clean filename up").unwrap();
    }
    assert_eq!(rules(&app)[0], "Clean filename");
    app.wait_for(r"label:/^Keeping IMG_4410.jpg from Downloads/")
        .unwrap();
    assert!(!app.screen().enabled("Move Clean filename up").unwrap());
    app.press("Move Clean filename down").unwrap();
    assert_eq!(rules(&app)[1], "Clean filename");
}

#[test]
fn a_rule_moves_by_dragging_it_and_leaves_the_order_when_dropped_below() {
    let mut app = review();
    let drag = |app: &mut Headless, rule: &str, by: f32| {
        app.drag(
            &format!("text:{rule}"),
            point(px(0.0), px(by)),
            DragOptions::default(),
        )
        .unwrap();
    };
    // Rows are 72 tall: to the upper half of the second.
    drag(&mut app, "Larger file", -150.0);
    assert_eq!(rules(&app)[..2], ["Higher resolution", "Larger file"]);
    drag(&mut app, "Higher resolution", 430.0);
    assert_eq!(rules(&app)[0], "Larger file");
    assert_eq!(count(&app, "Move Higher resolution up"), 0);
    assert_eq!(count(&app, r"label:/^Move .* up$/"), 4);
}

#[test]
fn a_switch_takes_a_rule_out_of_use_and_back_in_at_the_end() {
    let mut app = review();
    app.press("role:switch[Higher resolution]").unwrap();
    assert_eq!(rules(&app)[0], "Original metadata");
    assert_eq!(rules(&app)[4], "Higher resolution");
    app.press("role:switch[Higher resolution]").unwrap();
    assert_eq!(rules(&app)[4], "Higher resolution");
    assert_eq!(count(&app, "Move Higher resolution up"), 1);
    for rule in [
        "Original metadata",
        "Better format",
        "Larger file",
        "Clean filename",
        "Higher resolution",
    ] {
        app.press(&format!("role:switch[{rule}]")).unwrap();
    }
    app.wait_for("No rule is in use, so every group needs your pick.")
        .unwrap();
    app.wait_for("8 groups need your pick and will stay where they are.")
        .unwrap();
    assert!(!app.shows("Move 10 files"));
}

#[test]
fn a_pressed_frame_is_kept_instead_until_the_rules_are_asked_again() {
    let mut app = review();
    app.press(r"label:/^Keep IMG_4410.jpg from Downloads/")
        .unwrap();
    app.wait_for(r"label:/^Keeping IMG_4410.jpg from Downloads/")
        .unwrap();
    assert_eq!(count(&app, r"label:/^Keep IMG_4410 \(1\).HEIC/"), 1);
    app.press("Use the rules for IMG_4410 (1).HEIC").unwrap();
    app.wait_for(r"label:/^Keeping IMG_4410 \(1\).HEIC/")
        .unwrap();
    assert_eq!(count(&app, r"label:/^Use the rules for/"), 0);
}

#[test]
fn the_menu_of_a_frame_keeps_more_than_one() {
    let mut app = review();
    app.right_click(r"label:/^Keep DSC_0871.jpg from To print/")
        .unwrap();
    app.choose_menu_item("Keep only this copy").unwrap();
    app.wait_for("Move 11 files").unwrap();
    app.right_click(r"label:/^Keep DSC_0871.jpg from Iceland 2023/")
        .unwrap();
    app.choose_menu_item("Keep this copy too").unwrap();
    app.wait_for("Move 10 files").unwrap();
    assert_eq!(count(&app, r"label:/^Keeping DSC_0871.jpg/"), 2);
    app.right_click(r"label:/^Keeping DSC_0871.jpg from To print/")
        .unwrap();
    app.choose_menu_item("Don’t keep this copy").unwrap();
    app.wait_for(r"label:/^Keep DSC_0871.jpg from To print/")
        .unwrap();
}

#[test]
fn a_group_picked_under_needs_your_pick_stays_until_the_filter_changes() {
    let mut app = review();
    app.press("role:button[Needs your pick 1]").unwrap();
    app.wait_for(r"label:/^Keep DSC_0871.jpg from Iceland 2023/")
        .unwrap();
    assert_eq!(count(&app, r"label:/^(Keep|Keeping) /"), 2);
    app.press(r"label:/^Keep DSC_0871.jpg from Iceland 2023/")
        .unwrap();
    app.wait_for(r"label:/^Keeping DSC_0871.jpg from Iceland 2023/")
        .unwrap();
    app.wait_for("Move 11 files").unwrap();
    app.press("role:button[Videos 2]").unwrap();
    assert_eq!(count(&app, r"label:/^Compare the copies of/"), 2);
    app.press("role:button[Needs your pick 0]").unwrap();
    app.wait_for("Nothing needs your pick").unwrap();
    app.press("Show all groups").unwrap();
    assert_eq!(count(&app, r"label:/^Compare the copies of/"), 8);
}

#[test]
fn moved_files_leave_their_place_and_come_back() {
    let mut app = review();
    app.press("Move 10 files").unwrap();
    app.wait_for("Open trash folder").unwrap();
    assert_eq!(count(&app, "text:In trash folder"), 10);
    // Under its new name, and no longer to be changed.
    assert!(
        !app.screen()
            .enabled(r"label:/^Keeping IMG_4410.HEIC from Camera Roll/")
            .unwrap()
    );
    app.press("Undo").unwrap();
    app.wait_for("Move 10 files").unwrap();
    assert_eq!(count(&app, "text:In trash folder"), 0);
    assert!(app.shows("Becomes IMG_4410.HEIC"));
}

#[test]
fn a_renamed_file_first_seen_after_the_move_has_its_picture() {
    let mut app = open("review", 960.0, 200.0);
    app.wait_for("Move 10 files").unwrap();
    assert_eq!(count(&app, "text:/^tokyo-night/"), 0);
    app.press("Move 10 files").unwrap();
    app.wait_for("Open trash folder").unwrap();
    app.set_viewport(size(px(1440.0), px(1000.0))).unwrap();
    app.wait_for(r"label:/^Keeping tokyo-night.jpg from Downloads/")
        .unwrap();
    app.settle();
    assert!(!app.shows("JPEG"), "a stand-in for a picture that is there");
}

#[test]
fn a_file_that_did_not_move_says_so_and_can_be_found_and_tried_again() {
    let mut app = open("stuck", 1440.0, 1000.0);
    app.wait_for("Not moved. Another program has it open. Close it there and try again.")
        .unwrap();
    assert!(
        app.shows("8 files moved, 2 stayed where they are. The reasons are under their pictures.")
    );
    app.press("Show 2 not moved").unwrap();
    app.wait_for("Not moved. It changed or went away in the meantime. Scan again to include it.")
        .unwrap();
    assert_eq!(count(&app, r"label:/^Compare the copies of/"), 2);
    app.press("Move 2 files").unwrap();
    app.wait_for("Everything moved").unwrap();
    app.press("Show all groups").unwrap();
    assert_eq!(count(&app, "text:In trash folder"), 10);
    assert!(!app.shows("Not moved"));
}

#[test]
fn preferred_folders_are_chosen_and_ranked() {
    let mut app = review();
    app.press("Choose preferred folders").unwrap();
    app.wait_for("Preferred folders").unwrap();
    for folder in ["Camera Roll", "Iceland 2023", "Drone"] {
        app.press(&format!("Remove {folder}")).unwrap();
    }
    app.wait_for("No folder chosen yet.").unwrap();
    app.type_text("label:Find a folder", "DOWN").unwrap();
    app.wait_for("Prefer Downloads, 5 files").unwrap();
    assert_eq!(count(&app, r"label:/^Prefer /"), 1);
    app.press("Prefer Downloads, 5 files").unwrap();
    app.wait_for("No folder has that in its name.").unwrap();
    app.clear("label:Find a folder").unwrap();
    app.press("Prefer Shared, 1 file").unwrap();
    app.press("Move Shared up").unwrap();
    app.press("Done").unwrap();
    // The first folder put the rule in use, last.
    assert_eq!(rules(&app)[5], "Preferred folder");
    app.wait_for("Shared, Downloads").unwrap();
    for _ in 0..5 {
        app.press("Move Preferred folder up").unwrap();
    }
    app.wait_for(r"label:/^Keeping tokyo-night.jpg from Shared/")
        .unwrap();
    app.wait_for(r"label:/^Keeping VID_20240817_1.mp4 from Downloads/")
        .unwrap();
}

#[test]
fn a_backup_is_settled_by_the_folders_the_user_prefers() {
    let mut app = open("backup", 1440.0, 1000.0);
    app.wait_for("41 groups that need your pick differ only by folder.")
        .unwrap();
    assert_eq!(rules(&app)[5], "Preferred folder");
    assert_eq!(count(&app, "Move Preferred folder up"), 0);
    // Not where the groups it is about do not show.
    app.press("role:button[Videos 11]").unwrap();
    assert_eq!(count(&app, "text:/differ only by folder/"), 0);
    app.press("role:button[Needs your pick 41]").unwrap();

    app.press("Choose a folder…").unwrap();
    app.wait_for("Folders with duplicates").unwrap();
    // The one that decides most is on top.
    let id = |selector: &str| app.screen().id(selector).unwrap();
    assert_eq!(
        id("label:/^Prefer / >> nth=0"),
        id("Prefer Camera, keeps 22 here")
    );
    let above = |app: &Headless, one: &str, other: &str| {
        let top = |folder: &str| {
            let row = format!("label:/^Prefer {folder}, keeps/");
            app.screen().layout(&row).unwrap().unwrap().bounds.top()
        };
        assert!(top(one) < top(other), "{one} is below {other}");
    };
    // Not the backup, though it would settle most: that would send the originals away.
    above(&app, "Camera", "Backup 2024");
    above(&app, "Camera", "Backup.*Camera");
    app.press("Prefer Camera, keeps 22 here").unwrap();
    app.wait_for("19 groups that need your pick differ only by folder.")
        .unwrap();
    // The rule is in use now, as the user chose a folder for it.
    app.wait_for("Decides 22 groups").unwrap();
    assert_eq!(count(&app, "Move Preferred folder up"), 1);
    app.press("Prefer Phone, keeps 9 here").unwrap();
    app.press("Prefer Videos, keeps 9 here").unwrap();
    // The popover does not go away under the pointer.
    app.wait_for("1 group that needs your pick differs only by folder.")
        .unwrap();
    app.press("Done").unwrap();
    app.wait_for_gone("Choose a folder…", Duration::from_secs(5))
        .unwrap();
    app.wait_for("role:button[Needs your pick 1]").unwrap();
}

#[test]
fn folders_chosen_before_are_used_again_from_the_line() {
    let mut app = open("thousands", 1440.0, 1000.0);
    app.wait_for("role:button[Needs your pick 1,177]").unwrap();
    app.wait_for("text:/differ only by folder/").unwrap();
    app.press("Choose a folder…").unwrap();
    app.wait_for("text:/^This rule is not in use. It would decide/")
        .unwrap();
    app.press("Use the preferred folders").unwrap();
    app.wait_for_gone("text:/^This rule is not in use/", Duration::from_secs(5))
        .unwrap();
    assert_eq!(count(&app, "Move Preferred folder up"), 1);
}

/// Whether the keyboard's focus is on `selector`.
fn is_focused(app: &Headless, selector: &str) -> bool {
    // The screen has no accessor for it, but says it when printed.
    let id = app.screen().id(selector).unwrap();
    let screen = format!("{:?}", app.screen());
    screen.contains(&format!("focused: Some({id:?})"))
        || screen.contains(&format!("key_focus: Some({id:?})"))
}

/// Presses `key` until the focus is on `selector`.
fn focus(app: &mut Headless, key: &str, selector: &str) {
    for _ in 0..60 {
        app.press_key(key).unwrap();
        if count(app, selector) == 1 && is_focused(app, selector) {
            return;
        }
    }
    panic!("{key} never reached {selector}");
}

#[test]
fn the_keyboard_reaches_and_presses_everything() {
    let mut app = review();
    // At an end of the order, the focus goes to the button that still works.
    focus(&mut app, "tab", "Move Original metadata up");
    app.press_key("space").unwrap();
    assert_eq!(rules(&app)[0], "Original metadata");
    assert!(is_focused(&app, "Move Original metadata down"));
    // The switch keeps the focus when its rule moves out of use.
    focus(&mut app, "tab", "role:switch[Original metadata]");
    app.press_key("space").unwrap();
    assert_eq!(rules(&app)[0], "Higher resolution");
    assert!(is_focused(&app, "role:switch[Original metadata]"));
    app.press_key("space").unwrap();

    focus(&mut app, "tab", "role:button[All 8]");
    app.press_key("right").unwrap();
    app.press_key("space").unwrap();
    app.wait_for(r"label:/^Keep DSC_0871.jpg from To print/")
        .unwrap();
    assert_eq!(count(&app, r"label:/^Compare the copies of/"), 1);
    focus(
        &mut app,
        "tab",
        r"label:/^Keep DSC_0871.jpg from Iceland 2023/",
    );
    app.press_key("right").unwrap();
    assert!(is_focused(
        &app,
        r"label:/^Keep DSC_0871.jpg from To print/"
    ));
    app.press_key("space").unwrap();
    app.wait_for(r"label:/^Keeping DSC_0871.jpg from To print/")
        .unwrap();
}

#[test]
fn tab_goes_on_through_groups_not_made_yet() {
    let mut app = open("review", 960.0, 640.0);
    app.wait_for("Move 10 files").unwrap();
    assert_eq!(count(&app, "Compare the copies of clip_0031.mov"), 0);
    focus(&mut app, "tab", "Compare the copies of clip_0031.mov");
}

#[test]
fn a_window_of_any_width_shows_every_copy() {
    let mut app = review();
    let frames = r"label:/^(Keep|Keeping) /";
    assert_eq!(count(&app, frames), 19);
    for (width, height) in [(960.0, 2400.0), (1200.0, 2000.0), (3440.0, 1400.0)] {
        app.set_viewport(size(px(width), px(height))).unwrap();
        assert_eq!(count(&app, frames), 19, "{width} wide");
        for at in 0..19 {
            let frame = app.screen().layout(&format!("{frames} >> nth={at}"));
            let right = frame.unwrap().unwrap().bounds.right();
            assert!(right <= px(width - 20.0), "frame {at} ends at {right:?}");
        }
    }
}

#[test]
fn thousands_of_groups_are_a_screenful_at_a_time() {
    let mut app = open("thousands", 1440.0, 1000.0);
    app.wait_for("Move 5,489 files").unwrap();
    let frames = r"label:/^(Keep|Keeping) /";
    let made = count(&app, frames);
    assert!(made < 80, "{made} frames of 12,600");
    app.wheel(
        "Compare the copies of IMG_4410-0000 (1).HEIC",
        point(px(0.0), px(200_000.0)),
    )
    .unwrap();
    app.wait_for(r"label:/^Keep(ing)? DSC_0192-\d+ \(1\).jpg/ >> nth=0")
        .unwrap();
    let made = count(&app, frames);
    assert!(made < 80, "{made} frames after scrolling");
    assert_eq!(count(&app, r"label:/IMG_4410-0000/"), 0);
    // A rule reaches the strips on screen, and only those are made again.
    app.press("role:switch[Clean filename]").unwrap();
    app.wait_for(r"text:/^Decides 1,111 groups$/").unwrap();
    assert!(count(&app, frames) < 80);
}

#[test]
fn the_skipped_files_are_a_press_away() {
    let mut app = open("thousands", 1440.0, 1000.0);
    app.wait_for("3 files were skipped, 2 of them only in the cloud.")
        .unwrap();
    app.press("Show the skipped files").unwrap();
    app.wait_for("Skipped files").unwrap();
    assert!(app.shows("1 file couldn’t be opened"));
    assert!(app.shows("2 files only in the cloud"));
    let broken = Path::new("Downloads").join("broken.jpg");
    app.wait_for(&broken.display().to_string()).unwrap();
}

#[test]
fn a_folder_that_would_not_open_is_called_a_folder() {
    let mut app = open("backup", 1440.0, 1000.0);
    app.wait_for("1 folder couldn’t be opened and was skipped.")
        .unwrap();
    app.press("Show the skipped files").unwrap();
    app.wait_for("1 folder couldn’t be opened").unwrap();
    let locked = Path::new("Backup 2024").join("Locked");
    app.wait_for(&locked.display().to_string()).unwrap();
}

#[test]
fn similar_shots_say_why_the_rules_do_not_decide() {
    let mut app = open("thousands", 1440.0, 1000.0);
    app.wait_for("role:button[Needs your pick 1,177]").unwrap();
    app.press("role:button[Needs your pick 1,177]").unwrap();
    app.wait_for("text:/Rules skip similar shots$/ >> nth=0")
        .unwrap();
    app.press(r"label:/^Keep IMG_4410-0008.jpg/").unwrap();
    app.wait_for("Undo your pick for IMG_4410-0008 (1).HEIC")
        .unwrap();
    assert_eq!(count(&app, r"text:/Your pick. Similar shots, 3 files$/"), 1);
    app.press("Undo your pick for IMG_4410-0008 (1).HEIC")
        .unwrap();
    app.wait_for("role:button[Needs your pick 1,177]").unwrap();
}

#[test]
fn a_popover_opened_with_the_keyboard_has_it() {
    let mut app = review();
    focus(&mut app, "tab", "Choose preferred folders");
    app.press_key("space").unwrap();
    app.wait_for("Folders with duplicates").unwrap();
    // The first one's way up is out: it is at the top.
    app.press_key("tab").unwrap();
    assert!(is_focused(&app, "Move Camera Roll down"));
    app.press_key("tab").unwrap();
    // The next folder's button is under the finger, and then the one before.
    for next in ["Iceland 2023", "Drone"] {
        app.press_key("space").unwrap();
        app.wait(Duration::from_millis(50)).unwrap();
        assert!(is_focused(&app, &format!("Remove {next}")), "{next}");
    }
    focus(&mut app, "tab", "label:/^Prefer Downloads/");
    app.press_key("space").unwrap();
    app.wait(Duration::from_millis(50)).unwrap();
    assert!(is_focused(&app, "label:/^Prefer Exports/"));
    app.press_key("escape").unwrap();
    app.wait(Duration::from_millis(500)).unwrap();
    assert!(is_focused(&app, "Choose preferred folders"));
}

#[test]
fn the_keyboard_goes_on_where_a_comparison_was_opened() {
    let mut app = review();
    focus(&mut app, "tab", "Compare the copies of DSC_0871.jpg");
    app.press_key("space").unwrap();
    app.wait_for("2 of 8").unwrap();
    app.press_key("n").unwrap();
    app.wait_for("3 of 8").unwrap();
    app.press_key("escape").unwrap();
    app.wait_for("Move 10 files").unwrap();
    assert!(is_focused(&app, "Compare the copies of DSC_0192.jpg"));
}
