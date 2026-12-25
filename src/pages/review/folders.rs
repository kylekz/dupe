//! Choosing the folders of the "Preferred folder" rule, and their order.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    rc::Rc,
};

use dupe_core::{ScanReport, rules::Rule};
use nsh_core::{EllipsizeMode, prelude::*};

use crate::{
    format,
    store::{Store, store},
    ui::*,
};

/// More folders than this get a field to find one in.
const MANY: usize = 8;
const ROW: f32 = 34.0;
/// How much of the list of folders shows at once, and of those chosen.
const LIST: f32 = 238.0;
const CHOSEN: f32 = 186.0;

/// A folder relative to the scanned one, as people write it.
pub fn folder_label(store: Store, folder: &Path) -> String {
    let label = store.report(|r| format::inside(&r.root, folder));
    label.unwrap_or_default()
}

/// Every folder with files of `report` in it or in a folder inside it, by
/// path, with how many. The scanned folder counts only its own files:
/// everything is inside it.
fn folders_in(report: &ScanReport) -> Vec<(PathBuf, usize)> {
    let mut direct: BTreeMap<&Path, usize> = BTreeMap::new();
    for file in &report.files {
        *direct.entry(file.folder()).or_default() += 1;
    }
    let mut folders: BTreeMap<&Path, usize> = BTreeMap::new();
    for (folder, files) in direct {
        for outer in folder.ancestors() {
            if !outer.as_os_str().is_empty() || folder.as_os_str().is_empty() {
                *folders.entry(outer).or_default() += files;
            }
        }
    }
    folders
        .into_iter()
        .map(|(folder, files)| (folder.to_owned(), files))
        .collect()
}

fn chosen(store: Store) -> Vec<PathBuf> {
    store.setting(|s| s.rules.preferred_folders.clone())
}

/// Adds `folder` after the others. The first one puts the rule in use: that
/// is what it is chosen for.
fn prefer(store: Store, folder: PathBuf) {
    store.change(|s| {
        let rules = &mut s.rules;
        if rules.preferred_folders.is_empty() && !rules.order.contains(&Rule::PreferredFolder) {
            rules.order.push(Rule::PreferredFolder);
        }
        if !rules.preferred_folders.contains(&folder) {
            rules.preferred_folders.push(folder);
        }
    });
}

/// "Choose…" on the rule's row, and what it opens.
pub fn folders_popover() -> impl IntoElement {
    let open = signal(false);
    let inside = element_ref();
    popover(open, inside)
        .placement(Placement::Right)
        .trigger(
            button()
                .label("Choose…")
                .accessibility_label("Choose preferred folders")
                .size(ButtonSize::XSmall),
        )
        .child(
            popover_panel(inside, "Preferred folders")
                .child(folder_picker().on_done(move || open.set(false))),
        )
}

/// The events of [`FolderPicker`].
#[derive(Debug, Clone, PartialEq, Event)]
pub enum FolderPickerEvent {
    Done,
}

/// The preferred folders in their order, and the others to add.
#[component]
pub fn FolderPicker(cx: Scope<FolderPickerEvent>) -> impl IntoElement {
    let store = store();
    let all = computed(move || Rc::new(store.report(folders_in).unwrap_or_default()));
    let typed = signal(SharedString::default());
    let others = computed(move || {
        let (chosen, typed) = (chosen(store), typed.get().trim().to_lowercase());
        let others: Vec<_> = all.with(|all| {
            all.iter()
                .filter(|(folder, _)| {
                    !chosen.contains(folder)
                        && (typed.is_empty()
                            || folder_label(store, folder).to_lowercase().contains(&typed))
                })
                .cloned()
                .collect()
        });
        Rc::new(others)
    });
    let (chosen_focus, others_focus) = (RowFocus::new(), RowFocus::new());
    let none_chosen = move || store.setting(|s| s.rules.preferred_folders.is_empty());
    view()
        .w(|| px((380.0 * font_scale()).clamp(380.0, 520.0)))
        .gap(px(12.0))
        .child(
            view()
                .gap(px(2.0))
                .child(
                    text("Preferred folders")
                        .type_subheading()
                        .role(AccessibilityRole::Header),
                )
                .child(
                    text("A copy in the first folder wins, then one in the second. Folders inside them count too.")
                        .type_small()
                        .text_color(muted),
                ),
        )
        .child(
            when(none_chosen, || {
                text("No folder chosen yet.").semibold()
            })
            .otherwise(move || {
                scroll()
                    .max_h(px(CHOSEN))
                    .border_t_1()
                    .border_color(line)
                    .child(each(
                        move || chosen(store),
                        |folder| folder.clone(),
                        move |folder, at| {
                            chosen_row(store, folder.get_untracked(), at, chosen_focus)
                        },
                    ))
            }),
        )
        .child(
            text("Folders with duplicates")
                .type_small()
                .semibold()
                .text_color(muted)
                .role(AccessibilityRole::Header),
        )
        .child(when(
            move || all.with(|all| all.len() > MANY),
            move || {
                text_input()
                    .label("Find a folder")
                    .placeholder("Find a folder")
                    .value(typed)
                    .on_change(move |next: &String| typed.set(next.clone().into()))
            },
        ))
        .child(
            when(
                move || others.with(|o| o.is_empty()),
                move || {
                    text(move || {
                        if typed.with(|t| t.trim().is_empty()) {
                            "Every folder is in the list above."
                        } else {
                            "No folder has that in its name."
                        }
                    })
                    .type_small()
                    .text_color(muted)
                },
            )
            .otherwise(move || {
                list(
                    move || others.with(|o| o.len()),
                    move |at| other_row(store, others, at, others_focus),
                )
                .key_at(move |i| others.with(|o| o.get(i).map(|(folder, _)| folder.clone())))
                .estimated_item_size(px(ROW))
                .h(move || {
                    let all = others.with(|o| o.len()) as f32 * ROW * font_scale();
                    px(all.min(LIST).min(window().height.0 * 0.3))
                })
                .mx(px(-8.0))
            }),
        )
        .child(
            button()
                .label("Done")
                .variant(ButtonVariant::Primary)
                .self_end()
                .on_press(move || cx.emit(FolderPickerEvent::Done)),
        )
}

/// A folder with its outer folders quieter than its own name.
fn folder_text(store: Store, folder: impl Fn() -> PathBuf + Copy + 'static) -> Text {
    let outer = move || {
        let folder = folder();
        let outer = folder.parent().filter(|p| !p.as_os_str().is_empty());
        outer.map_or_else(String::new, |p| {
            format!("{}{}", p.display(), std::path::MAIN_SEPARATOR)
        })
    };
    let own = move || {
        let folder = folder();
        match folder.file_name() {
            Some(name) => name.to_string_lossy().into_owned(),
            None => folder_label(store, &folder),
        }
    };
    text(outer)
        .text_color(muted)
        .child(text(own).text_color(ink))
        .number_of_lines(1)
        .text_overflow(EllipsizeMode::Head)
        .flex_shrink(1.0)
}

fn chosen_row(
    store: Store,
    folder: PathBuf,
    at: ReadSignal<usize>,
    focus: RowFocus,
) -> impl IntoElement {
    let label = folder_label(store, &folder);
    let folder = stored(folder);
    let of = move || folder.with(|f| f.clone());
    let count = move || store.setting(|s| s.rules.preferred_folders.len());
    let remove = element_ref();
    let leave = focus.row(remove, move || at.get(), move |gone| last_or(gone, count()));
    let step = move |by: isize| {
        let from = at.get_untracked();
        let to = from.saturating_add_signed(by);
        store.change(|s| {
            let folders = &mut s.rules.preferred_folders;
            if from.max(to) < folders.len() {
                folders.swap(from, to);
            }
        });
    };
    view()
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .min_h(px(36.0))
        .border_b_1()
        .border_color(line)
        .child(
            text(move || (at.get() + 1).to_string())
                .w(px(18.0))
                .flex_none()
                .font_weight(FontWeight::BOLD),
        )
        .child(folder_text(store, of).semibold().flex_1())
        .child(
            view()
                .flex_row()
                .flex_none()
                .gap(px(2.0))
                .child(movers(
                    &label,
                    move || at.get() == 0,
                    move || at.get() + 1 == count(),
                    step,
                ))
                .child(
                    icon_button()
                        .icon(IconName::Close)
                        .label(format!("Remove {label}"))
                        .quiet(true)
                        .element_ref(&remove)
                        .on_press(move || {
                            leave();
                            let folder = of();
                            store.change(|s| s.rules.preferred_folders.retain(|f| *f != folder));
                        }),
                ),
        )
}

/// Row `at`, or the last of `count` when there are not as many.
fn last_or(at: usize, count: usize) -> Option<usize> {
    Some(at.min(count.checked_sub(1)?))
}

fn other_row(
    store: Store,
    others: Memo<Rc<Vec<(PathBuf, usize)>>>,
    at: Position,
    focus: RowFocus,
) -> impl IntoElement {
    let row = computed(move || {
        others
            .with(|o| o.get(at.index()).cloned())
            .unwrap_or_default()
    });
    let copies = move || format::plural(row.with(|r| r.1), "file");
    let one = OnePress::new();
    let own = element_ref();
    let heir = move |gone| last_or(gone, others.with(|o| o.len()));
    let leave = focus.row(own, move || at.index(), heir);
    row_button()
        .element_ref(&own)
        .h(move || px(ROW * font_scale()))
        .accessibility_label(move || {
            let folder = row.with(|r| folder_label(store, &r.0));
            Some(format!("Prefer {folder}, {}", copies()).into())
        })
        .on_mouse_up(move |e: &MouseEvent| one.released(e))
        .on_press(move || {
            // The next folder comes under the pointer when this one leaves.
            let folder = row.with_untracked(|r| r.0.clone());
            if one.takes(folder.display().to_string().into()) {
                leave();
                prefer(store, folder);
            }
        })
        .child(icon(IconName::Folder, 16.0))
        .child(folder_text(store, move || row.with(|r| r.0.clone())).flex_1())
        .child(
            text(copies)
                .type_small()
                .text_color(muted)
                .tabular_nums()
                .flex_none(),
        )
}

#[cfg(test)]
mod tests {
    use dupe_core::{Format, MediaFile, MediaInfo};

    use super::*;

    #[test]
    fn a_folder_counts_what_is_inside_it() {
        let file = |rel: &str| MediaFile {
            path: Path::new("/p").join(rel),
            rel: rel.into(),
            format: Format::Jpeg,
            size: 1,
            modified_ms: None,
            info: MediaInfo::default(),
        };
        let report = ScanReport {
            files: [
                "a.jpg",
                "Roll/2024/08/b.jpg",
                "Roll/2024/c.jpg",
                "Roll/d.jpg",
            ]
            .map(file)
            .into(),
            ..ScanReport::default()
        };
        let folders = folders_in(&report);
        let folders: Vec<_> = folders
            .iter()
            .map(|(folder, files)| (folder.to_str().unwrap(), *files))
            .collect();
        assert_eq!(folders[0], ("", 1));
        assert_eq!(folders[1], ("Roll", 3));
        assert_eq!(folders[2].1, 2);
        assert_eq!(folders[3].1, 1);
    }
}
