//! "Where should duplicates go?", the same on the new scan's page and in the
//! review's popover.

use std::path::{Path, PathBuf};

use dupe_core::trash::TrashPlace;
use nsh_core::{LiveRegion, prelude::*};

use crate::{
    format,
    store::{place_label, store},
    ui::*,
};

/// The file the example is about.
fn example() -> PathBuf {
    Path::new("Downloads").join("IMG_4410.jpg")
}

fn name_of(place: &TrashPlace) -> Option<&str> {
    match place {
        TrashPlace::InScanned { name } | TrashPlace::NextToFile { name } => Some(name),
        TrashPlace::Folder { .. } => None,
    }
}

/// The choice itself. `wide` lays the options out in a row.
#[derive(Debug, Clone, PartialEq, Props)]
pub struct PlacePickerProps {
    #[prop(default)]
    pub wide: Prop<bool>,
}

/// The three places, the folder's name or path, and an example, or what is
/// wrong with the place. While it shows, the store keeps checking the folder
/// and the place ([`Store::keep_checking`](crate::store::Store::keep_checking)).
#[component]
pub fn PlacePicker(props: PlacePickerProps) -> impl IntoElement {
    let store = store();
    store.keep_checking();
    let wide = props.wide.get_untracked();
    let own_name = move || store.setting(|s| name_of(&s.trash).map(str::to_owned));
    let own_folder = move || {
        store.setting(|s| match &s.trash {
            TrashPlace::Folder { path } => Some(path.clone()),
            _ => None,
        })
    };
    // What an option had when another one was chosen, for when it is chosen again.
    let name = signal(untracked(|| {
        own_name().unwrap_or_else(|| store.trash_name().to_string())
    }));
    let folder = signal(
        untracked(own_folder)
            .unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join("Dupe trash")),
    );
    let place = move |at: usize| {
        let name = || own_name().unwrap_or_else(|| name.get());
        match at {
            0 => TrashPlace::InScanned { name: name() },
            1 => TrashPlace::NextToFile { name: name() },
            _ => TrashPlace::Folder {
                path: own_folder().unwrap_or_else(|| folder.get()),
            },
        }
    };
    let choose = move |at: usize| {
        let next = untracked(|| place(at));
        batch(|| {
            if let Some(now) = untracked(own_name) {
                name.set(now);
            }
            if let Some(now) = untracked(own_folder) {
                folder.set(now);
            }
            store.change(|s| s.trash = next);
        });
    };
    let current = computed(move || {
        store.setting(|s| match s.trash {
            TrashPlace::InScanned { .. } => 0,
            TrashPlace::NextToFile { .. } => 1,
            TrashPlace::Folder { .. } => 2,
        })
    });
    let option = move |at: usize, label: &'static str| {
        radio()
            .label(label)
            .note(move || {
                Some(match place(at) {
                    TrashPlace::NextToFile { name } => {
                        let folder = store.folder().join("Downloads").join(name);
                        format!("{}, and so on", format::path(&folder)).into()
                    }
                    place => place_label(&store.folder(), &place),
                })
            })
            .checked(move || current.get() == at)
            .on_select(move || choose(at))
            .when(wide, |r| r.flex_1().min_w(px(0.0)))
    };
    let options = radio_group("Where should duplicates go?")
        .map(|g| {
            if wide {
                g.flex_row().gap(px(16.0))
            } else {
                g.gap(px(14.0))
            }
        })
        .child(option(0, "In the scanned folder"))
        .child(option(1, "Next to each file"))
        .child(option(2, "Another folder"));

    let problem = computed(move || store.place_problem());
    let detail = when(
        move || current.get() < 2,
        move || {
            view()
                .flex_row()
                .flex_none()
                .gap(px(10.0))
                .child(text("Folder name").medium().line_height(px(34.0)))
                .child(
                    text_input()
                        .label("Folder name")
                        .value(move || store.trash_name())
                        .wrong(move || problem.with(Option::is_some))
                        .w(px(150.0))
                        .on_change(move |typed: &String| store.name_trash(typed)),
                )
        },
    )
    .otherwise(move || {
        button()
            .label("Choose folder…")
            .self_start()
            .on_press(move || store.browse_trash())
    });
    let goes = computed(move || {
        let to = store.destination(&example());
        SharedString::from(format::path(to.parent().unwrap_or(Path::new(""))))
    });
    let sentence = move || {
        text(format!("{} would go to ", example().display()))
            .text_color(muted)
            .child(text(goes).semibold().text_color(ink))
            .child(text(move || {
                if wide {
                    let folder = store.folder_label();
                    format!(". Scans skip the trash folder, and Dupe remembers this for {folder}.")
                } else {
                    String::new()
                }
            }))
            .when(!wide, |t| t.type_small())
    };
    let explained = when(
        move || problem.with(Option::is_some),
        move || {
            text(move || problem.get().unwrap_or_default())
                .text_color(danger)
                .accessibility_live_region(|| LiveRegion::Polite)
                .when(!wide, |t| t.type_small())
        },
    )
    .otherwise(sentence);
    view()
        .gap(px(if wide { 16.0 } else { 14.0 }))
        .child(options)
        .map(|v| {
            if wide {
                v.child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(20.0))
                        .child(detail)
                        .child(view().flex_1().min_w(px(0.0)).child(explained)),
                )
            } else {
                v.child(detail).child(explained)
            }
        })
}

/// The review's Change… button and what it opens.
pub fn place_popover() -> impl IntoElement {
    let open = signal(false);
    popover()
        .placement(Placement::Top)
        // Clear of the footer it opens from.
        .offset(px(24.0))
        .open(move || Some(open.get()))
        .on_open_change(move |e: &nsh_base::PopoverEvent| {
            if let nsh_base::PopoverEvent::OpenChange(next, _) = e {
                open.set(*next);
            }
        })
        .trigger(button().label("Change…").size(ButtonSize::XSmall))
        .child(
            view()
                .w(px(398.0))
                .gap(px(14.0))
                .child(text("Where should duplicates go?").type_subheading())
                .child(place_picker())
                .child(
                    button()
                        .label("Done")
                        .variant(ButtonVariant::Primary)
                        .self_end()
                        .on_press(move || open.set(false)),
                ),
        )
}
