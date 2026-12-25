//! The comparison as a user goes through it, headless, on the demo's sample data.

use std::{sync::Once, time::Duration};

use nsh_core::{
    Checked, ViewKind,
    element::Root,
    platform::{Idiom, Os},
    prelude::*,
};
use nsh_engine::EngineConfig;
use nsh_testing::{DragOptions, Headless};

const LINE: &str = "role:adjustable";

/// The app with the first of the sample's groups open: a HEIC, a smaller JPEG
/// of it and a copy of that.
fn start() -> Headless {
    static DEMO: Once = Once::new();
    // Before any app starts, and never changed after.
    DEMO.call_once(|| unsafe { std::env::set_var("DUPE_DEMO", "compare") });
    let tokens = nsh_base::tokens_of(Some(dupe::THEME)).expect("theme.json parses");
    let mut config = EngineConfig::new(Root::of::<dupe::App>().tokens(tokens));
    config.environment.os = Os::Windows;
    config.environment.idiom = Idiom::Desktop;
    config.environment.file_requests = true;
    let mut app = Headless::start(config).expect("the app starts");
    app.set_viewport(size(px(1440.0), px(1000.0))).unwrap();
    app.wait_for("Kept for its resolution").unwrap();
    app
}

/// Where the line between the copies is, from 0 to 100, as a screen reader hears it.
fn line_at(app: &Headless) -> f32 {
    let line = app.screen().accessibility(Some(LINE)).unwrap();
    let value = line.expect("the line is a slider").value;
    value.expect("it has a value").parse().unwrap()
}

fn is_checked(app: &Headless, name: &str) -> bool {
    let state = app
        .screen()
        .accessibility_state(&format!("{name} >> nth=0"));
    state.unwrap().checked == Some(Checked::True)
}

/// The box the pictures are drawn in, larger than the page when zoomed.
fn picture(app: &mut Headless) -> Bounds<Points> {
    for _ in 0..100 {
        let nodes = app.screen().layout_nodes();
        let pictures = nodes.iter().filter(|n| n.kind == ViewKind::Image);
        let width = |n: &&nsh_testing::LayoutNode| n.bounds.size.width.0;
        if let Some(widest) = pictures.max_by(|a, b| width(a).total_cmp(&width(b))) {
            return widest.bounds;
        }
        // Previews are made in the background.
        app.wait(Duration::from_millis(50)).unwrap();
    }
    panic!("no picture shows");
}

fn radio(name: &str) -> String {
    format!("role:radio[/^{name}/]")
}

#[test]
fn it_opens_on_the_kept_copy_against_the_next() {
    let app = start();
    for text in [
        "IMG_4410",
        "Same picture, 3 copies",
        "1 of 8",
        "1. Resolution",
        "4032 × 3024",
        "Has “- Copy”",
        "Picked by your rules. Becomes IMG_4410.HEIC",
        "Half the resolution, metadata stripped",
    ] {
        assert!(app.shows(text), "{text}");
    }
    // A row of the table says all of it to a screen reader.
    let rows = "role:row[/^1. Resolution. IMG_4410 .1..HEIC: 4032 × 3024, best. IMG_4410.jpg: 2048 × 1536/]";
    assert!(app.screen().matches(rows).unwrap());
    let line = "label:Line between IMG_4410 (1).HEIC on the left and IMG_4410.jpg on the right";
    assert!(app.screen().matches(line).unwrap());
    assert_eq!(line_at(&app), 50.0);
}

#[test]
fn the_line_follows_the_pointer_and_the_arrow_keys() {
    let mut app = start();
    app.press_keys(&["right", "right", "right"]).unwrap();
    assert_eq!(line_at(&app), 53.0);
    app.press_key("left").unwrap();
    assert_eq!(line_at(&app), 52.0);
    let by = point(px(95.2), px(40.0));
    app.drag(LINE, by, DragOptions::default()).unwrap();
    // The box is 952 points wide here.
    assert!((line_at(&app) - 62.0).abs() < 0.2, "{}", line_at(&app));
}

#[test]
fn zoom_counts_the_sharper_copys_pixels_and_a_drag_moves_the_picture() {
    let mut app = start();
    assert_eq!(picture(&mut app).size.width.0, 952.0);
    app.press("2×").unwrap();
    let before = picture(&mut app);
    assert_eq!(before.size, size(px(8064.0), px(6048.0)));
    let line = line_at(&app);
    // Beside the line: the picture moves and the line stays.
    let from = "label:/^Line between/ >> nth=0";
    let bounds = app.screen().layout(from).unwrap().unwrap().bounds;
    assert_eq!(bounds.size.width.0, 40.0);
    app.press_key("shift+right").unwrap();
    assert!((picture(&mut app).origin.x.0 - (before.origin.x.0 - 95.2)).abs() < 0.6);
    assert_eq!(line_at(&app), line);
    app.press_key("z").unwrap();
    assert_eq!(picture(&mut app).size.width.0, 16128.0);
    app.press_key("z").unwrap();
    assert_eq!(picture(&mut app).size.width.0, 952.0);
}

#[test]
fn a_pick_overrules_the_rules_and_goes_back_to_them() {
    let mut app = start();
    assert!(is_checked(&app, &radio("IMG_4410 .1..HEIC")));
    app.press(&radio("IMG_4410 - Copy.jpg")).unwrap();
    app.wait_for("Your pick overrules the rules").unwrap();
    // The copy picked was not on screen: it is now, against the same one.
    app.wait_for(
        "label:Line between IMG_4410 - Copy.jpg on the left and IMG_4410.jpg on the right",
    )
    .unwrap();
    app.press("All three").unwrap();
    app.wait_for("Keeping all three").unwrap();
    app.press("Back to the rules").unwrap();
    app.wait_for("Kept for its resolution").unwrap();
    app.press_key("2").unwrap();
    app.wait_for("Your pick overrules the rules").unwrap();
    // The rules' own choice is the rules' again.
    app.press_key("1").unwrap();
    app.wait_for("Kept for its resolution").unwrap();
    assert!(!app.shows("Back to the rules"));
}

#[test]
fn several_copies_can_stay_but_never_none() {
    let mut app = start();
    app.press("Keep several").unwrap();
    app.wait_for("role:checkbox[/^IMG_4410 .1..HEIC/]").unwrap();
    // The only one kept cannot be let go of.
    assert!(
        !app.screen()
            .enabled("role:checkbox[/^IMG_4410 .1..HEIC/]")
            .unwrap()
    );
    app.press("role:checkbox[/^IMG_4410.jpg/]").unwrap();
    app.wait_for("Keeping 2 of 3").unwrap();
    app.press("role:checkbox[/^IMG_4410 .1..HEIC/]").unwrap();
    app.wait_for("Your pick overrules the rules").unwrap();
    app.press("Keep one").unwrap();
    app.wait_for(&radio("IMG_4410.jpg")).unwrap();
    assert!(is_checked(&app, &radio("IMG_4410.jpg")));
}

#[test]
fn next_and_previous_go_through_the_groups_and_keep_the_zoom() {
    let mut app = start();
    app.press("4×").unwrap();
    app.press("Next group").unwrap();
    app.wait_for("Needs your pick").unwrap();
    app.wait_for("2 of 8").unwrap();
    assert!(app.shows("Identical, 2 copies"));
    // Both have one name, so the folder tells them apart.
    assert!(app.shows("DSC_0871.jpg in To print"));
    assert!(app.shows("In Iceland 2023"));
    assert!(picture(&mut app).size.width.0 > 20_000.0);
    // The keyboard's place stays on the button: it is the same one.
    app.press_key("1").unwrap();
    app.wait_for("Kept by your pick").unwrap();
    app.press_key("p").unwrap();
    app.wait_for("Kept for its resolution").unwrap();
    assert!(!app.screen().enabled("Previous group").unwrap());
    for _ in 0..7 {
        app.press_key("n").unwrap();
    }
    app.wait_for("8 of 8").unwrap();
    assert!(app.shows("These are stills from the same moment of each video."));
    assert!(!app.screen().enabled("Next group").unwrap());
}

#[test]
fn a_video_opens_in_the_systems_player() {
    let mut app = start();
    for _ in 0..4 {
        app.press_key("n").unwrap();
    }
    app.press("Open VID_20240817_1.mp4 in your video player")
        .unwrap();
    app.wait(Duration::from_millis(200)).unwrap();
    let asked = format!("{:?}", app.screen().file_requests());
    assert!(asked.contains("VID_20240817_1.mp4"), "{asked}");
}

#[test]
fn the_groups_that_need_a_pick_come_one_after_the_other() {
    let mut app = start();
    app.press("All groups").unwrap();
    // The rules decide all but one of the sample.
    app.press("role:button[/^Needs your pick/]").unwrap();
    app.press("Compare the copies of DSC_0871.jpg").unwrap();
    app.wait_for("1 left to pick").unwrap();
    app.press_key("1").unwrap();
    // It got its pick, so it is no longer one of them; it stays on screen.
    app.wait_for("None left to pick").unwrap();
    assert!(app.shows("Kept by your pick"));
    assert!(!app.screen().enabled("Next group").unwrap());
}

#[test]
fn a_group_with_files_in_the_trash_folder_cannot_change() {
    let mut app = start();
    app.press("All groups").unwrap();
    app.press("Move 10 files").unwrap();
    app.wait_for("Undo").unwrap();
    app.press("Compare the copies of IMG_4410 (1).HEIC")
        .unwrap();
    app.wait_for("Copies from here are in the trash folder. Restore them there to choose again.")
        .unwrap();
    assert!(!app.screen().enabled(&radio("IMG_4410.jpg")).unwrap());
    assert!(!app.shows("Keep several"));
    // The kept copy lost its "(1)".
    let line = "label:Line between IMG_4410.HEIC on the left and IMG_4410.jpg on the right";
    assert!(app.screen().matches(line).unwrap());
    app.press_key("2").unwrap();
    app.wait(Duration::from_millis(200)).unwrap();
    assert!(app.shows("Kept for its resolution"));
}
