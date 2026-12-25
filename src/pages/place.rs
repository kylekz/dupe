//! "Where should duplicates go?", the same on the new scan's page and in the
//! review's popover.

use std::path::{Path, PathBuf};

use dupe_core::trash::TrashPlace;
use nsh_core::prelude::*;

use crate::{
    format,
    store::{Store, place_label},
    ui::*,
};

/// The name a trash folder starts with.
const DEFAULT_NAME: &str = "!trash";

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

/// The three places, the folder's name or path, and an example.
#[component]
pub fn PlacePicker(props: PlacePickerProps) -> impl IntoElement {
    let store = crate::store::store();
    let wide = props.wide.get_untracked();
    // What the field holds, which may not be a name yet: only a good one is kept.
    let typed = signal(SharedString::from(
        store
            .setting(|s| name_of(&s.trash).map(str::to_owned))
            .unwrap_or_else(|| DEFAULT_NAME.to_owned()),
    ));
    let name = move || {
        let kept = store.setting(|s| name_of(&s.trash).map(str::to_owned));
        kept.unwrap_or_else(|| DEFAULT_NAME.to_owned())
    };
    // The folder of its own, kept while another option is on.
    let elsewhere = signal(store.setting(|s| {
        match &s.trash {
            TrashPlace::Folder { path } => path.clone(),
            _ => dirs::picture_dir()
                .or_else(dirs::home_dir)
                .unwrap_or_default()
                .join("Dupe trash"),
        }
    }));
    effect(move || {
        if let Some(path) = store.setting(|s| match &s.trash {
            TrashPlace::Folder { path } => Some(path.clone()),
            _ => None,
        }) {
            elsewhere.set(path);
        }
    });
    let place = move |at: usize| match at {
        0 => TrashPlace::InScanned { name: name() },
        1 => TrashPlace::NextToFile { name: name() },
        _ => TrashPlace::Folder {
            path: elsewhere.get(),
        },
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
                Some(match at {
                    1 => {
                        let folder = store.folder().join("Downloads").join(name());
                        format!("{}, and so on", format::path(&folder)).into()
                    }
                    _ => place_label(&store.folder(), &place(at)),
                })
            })
            .checked(move || current.get() == at)
            .on_select(move || {
                let next = untracked(|| place(at));
                store.change(|s| s.trash = next);
            })
            .when(wide, |r| r.flex_1())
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
                        .value(typed)
                        .error(move || store.name_problem(&typed.get()))
                        .w(px(150.0))
                        .on_change(move |next: &String| {
                            typed.set(next.clone().into());
                            if untracked(|| store.name_problem(next)).is_none() {
                                store.change(|s| {
                                    if let TrashPlace::InScanned { name }
                                    | TrashPlace::NextToFile { name } = &mut s.trash
                                    {
                                        name.clone_from(next);
                                    }
                                });
                            }
                        }),
                )
        },
    )
    .otherwise(move || {
        button()
            .label("Choose folder…")
            .self_start()
            .on_press(move || store.browse_trash())
    });
    let example = move || {
        let goes = format::path(
            store
                .destination(&example())
                .parent()
                .unwrap_or(Path::new("")),
        );
        let rest = if wide {
            format!(
                ". Scans skip the trash folder, and Dupe remembers this for {}.",
                store.folder_label()
            )
        } else {
            String::new()
        };
        (goes, rest)
    };
    let example = computed(example);
    let sentence = text(format!("{} would go to ", self::example().display()))
        .text_color(muted)
        .child(
            text(move || example.with(|e| e.0.clone()))
                .semibold()
                .text_color(ink),
        )
        .child(text(move || example.with(|e| e.1.clone())))
        .when(!wide, |t| t.type_small());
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
                        .child(sentence.flex_1()),
                )
            } else {
                v.child(detail).child(sentence)
            }
        })
}

/// The review's Change… button and what it opens.
pub fn place_popover(store: Store) -> impl IntoElement {
    let _ = store;
    let open = signal(false);
    popover()
        .placement(Placement::Top)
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
