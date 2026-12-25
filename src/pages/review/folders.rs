//! Choosing the folders of the "Preferred folder" rule, and their order.

use std::{
    cmp::Reverse,
    collections::BTreeMap,
    path::{Path, PathBuf},
    rc::Rc,
};

use dupe_core::{ScanReport, rules::Rule};
use nsh_core::{EllipsizeMode, prelude::*};

use crate::{
    format,
    store::{Filter, Store, store},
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

fn is_in_use(store: Store) -> bool {
    store.setting(|s| s.rules.order.contains(&Rule::PreferredFolder))
}

/// Adds `folder` after the others, and puts the rule in use: that is what it
/// is chosen for.
fn prefer(store: Store, folder: PathBuf) {
    store.change(|s| {
        let rules = &mut s.rules;
        if !rules.order.contains(&Rule::PreferredFolder) {
            rules.order.push(Rule::PreferredFolder);
        }
        if !rules.preferred_folders.contains(&folder) {
            rules.preferred_folders.push(folder);
        }
    });
}

/// "Choose…" on the rule's row, and what it opens.
pub fn folders_popover() -> impl IntoElement {
    let choose = button()
        .label("Choose…")
        .accessibility_label("Choose preferred folders");
    picker_popover(signal(false), Placement::Right, choose)
}

/// How many groups the line says something about: fewer are picked sooner than
/// a folder is chosen.
const WORTH_A_LINE: usize = 10;

/// "724 groups that need your pick differ only by folder.", and the way to
/// settle them. The owner holds `choosing`: the line stays while the popover it
/// opens does, though each choice there leaves it less to say.
pub fn ties_line(store: Store, choosing: Signal<bool>) -> impl IntoElement {
    let ties = computed(move || store.plan(|p| p.ties.groups));
    let shows = move || {
        let here = matches!(store.filter(), Filter::All | Filter::NeedsPick);
        choosing.get() || here && ties.get() >= WORTH_A_LINE
    };
    when(shows, move || {
        view()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_x(px(10.0))
            .gap_y(px(4.0))
            .pb(px(10.0))
            .child(
                text(move || match ties.get() {
                    0 => "No group that needs your pick differs only by folder.".into(),
                    1 => "1 group that needs your pick differs only by folder.".into(),
                    n => format!(
                        "{} that need your pick differ only by folder.",
                        format::plural(n, "group")
                    ),
                })
                .type_small()
                .text_color(muted)
                .flex_shrink(1.0),
            )
            .child(picker_popover(
                choosing,
                Placement::Bottom,
                button().label("Choose a folder…"),
            ))
    })
}

/// `button`, and the popover with the folders that it opens.
fn picker_popover(
    open: Signal<bool>,
    placement: Placement,
    button: ButtonElement,
) -> impl IntoElement {
    let inside = element_ref();
    popover(open, inside)
        .placement(placement)
        .trigger(button.size(ButtonSize::XSmall))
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
    let ties = computed(move || store.plan(|p| Rc::new(p.ties.clone())));
    let others = computed(move || {
        let (chosen, typed) = (chosen(store), typed.get().trim().to_lowercase());
        let decides = |folder: &PathBuf| ties.with(|t| t.folders.get(folder).copied());
        let mut others: Vec<_> = all.with(|all| {
            all.iter()
                .filter(|(folder, _)| {
                    !chosen.contains(folder)
                        && (typed.is_empty()
                            || folder_label(store, folder).to_lowercase().contains(&typed))
                })
                .map(|(folder, files)| Other {
                    decides: decides(folder).unwrap_or(0),
                    folder: folder.clone(),
                    files: *files,
                })
                .collect()
        });
        others.sort_by_key(Other::rank);
        Rc::new(others)
    });
    let (chosen_focus, others_focus) = (RowFocus::new(), RowFocus::new());
    let none_chosen = move || store.setting(|s| s.rules.preferred_folders.is_empty());
    let idle = computed(move || !none_chosen() && !is_in_use(store));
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
                    text("The copy in the first folder stays, then one in the second. The others go to the trash folder.")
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
        .child(when(
            move || idle.get(),
            move || {
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        text(move || match ties.with(|t| t.chosen) {
                            0 => "This rule is not in use.".into(),
                            n => format!(
                                "This rule is not in use. It would decide {}.",
                                format::plural(n, "group")
                            ),
                        })
                        .type_small()
                        .flex_1(),
                    )
                    .child(
                        button()
                            .label("Use it")
                            .accessibility_label("Use the preferred folders")
                            .size(ButtonSize::XSmall)
                            .on_press(move || store.use_rule(Rule::PreferredFolder, true)),
                    )
            },
        ))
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
                .key_at(move |i| others.with(|o| o.get(i).map(|other| other.folder.clone())))
                .estimated_item_size(px(ROW))
                .h(move || {
                    let all = others.with(|o| o.len()) as f32 * ROW * font_scale();
                    // In the lowest window it all fits, with five folders chosen.
                    let share = if idle.get() { 0.23 } else { 0.3 };
                    px(all.min(LIST).min(window().height.0 * share))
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

/// A folder to choose.
#[derive(Debug, Clone, Default, PartialEq)]
struct Other {
    folder: PathBuf,
    files: usize,
    /// How many of the groups that need a pick it would decide.
    decides: usize,
}

impl Other {
    /// `Keeps 412 here`, or `5 files` where it decides none. It says what stays, as
    /// "decides" would not tell that the copies elsewhere are the ones to go.
    fn says(&self) -> String {
        match self.decides {
            0 => format::plural(self.files, "file"),
            n => format!("Keeps {} here", format::count(n)),
        }
    }

    /// Those that decide most come first, and of those that decide as many the one
    /// nearest the top. But a backup holds a copy of everything, so it would head
    /// the list, and choosing it would send the originals away: folders that sound
    /// spare come after the others. The ones that decide nothing stay in order of path.
    fn rank(&self) -> (bool, bool, Reverse<usize>, usize) {
        match self.decides {
            0 => (true, false, Reverse(0), 0),
            n => (
                false,
                sounds_spare(&self.folder),
                Reverse(n),
                self.folder.components().count(),
            ),
        }
    }
}

/// The folder, or one it is in, has a name people give to second copies.
fn sounds_spare(folder: &Path) -> bool {
    const SPARE: [&str; 14] = [
        "backup",
        "backups",
        "bak",
        "old",
        "copy",
        "copies",
        "archive",
        "archives",
        "download",
        "downloads",
        "temp",
        "tmp",
        "recovered",
        "sicherung",
    ];
    let name = folder.to_string_lossy().to_lowercase();
    name.split(|c: char| !c.is_alphanumeric())
        .any(|word| SPARE.contains(&word))
}

fn other_row(
    store: Store,
    others: Memo<Rc<Vec<Other>>>,
    at: Position,
    focus: RowFocus,
) -> impl IntoElement {
    let row = computed(move || {
        others
            .with(|o| o.get(at.index()).cloned())
            .unwrap_or_default()
    });
    let decides = computed(move || row.with(|r| r.decides > 0));
    let one = OnePress::new();
    let own = element_ref();
    let heir = move |gone| last_or(gone, others.with(|o| o.len()));
    let leave = focus.row(own, move || at.index(), heir);
    row_button()
        .element_ref(&own)
        .h(move || px(ROW * font_scale()))
        .accessibility_label(move || {
            let (folder, says) =
                row.with(|r| (folder_label(store, &r.folder), r.says().to_lowercase()));
            Some(format!("Prefer {folder}, {says}").into())
        })
        .on_mouse_up(move |e: &MouseEvent| one.released(e))
        .on_press(move || {
            // The next folder comes under the pointer when this one leaves.
            let folder = row.with_untracked(|r| r.folder.clone());
            if one.takes(folder.display().to_string().into()) {
                leave();
                prefer(store, folder);
            }
        })
        .child(icon(IconName::Folder, 16.0))
        .child(folder_text(store, move || row.with(|r| r.folder.clone())).flex_1())
        .child(
            text(move || row.with(Other::says))
                .type_small()
                .text_color(move || if decides.get() { ink() } else { muted() })
                .tabular_nums()
                .flex_none(),
        )
}

#[cfg(test)]
mod tests {
    use dupe_core::{Format, MediaFile, MediaInfo};

    use super::*;

    #[test]
    fn a_backup_does_not_head_the_list() {
        let other = |folder: &str, decides| Other {
            folder: folder.into(),
            files: 9,
            decides,
        };
        let mut others = vec![
            other("Backup 2024", 705),
            other("Backup 2024/old laptop/Camera", 512),
            other("Camera", 528),
            other("Camera/2023", 528),
            other("Downloads", 40),
            other("Empty of ties", 0),
            other("Goldfish", 3),
            other("Another", 0),
        ];
        others.sort_by_key(Other::rank);
        let names: Vec<_> = others.iter().map(|o| o.folder.to_str().unwrap()).collect();
        assert_eq!(
            names,
            [
                "Camera",
                "Camera/2023",
                "Goldfish",
                "Backup 2024",
                "Backup 2024/old laptop/Camera",
                "Downloads",
                "Empty of ties",
                "Another",
            ]
        );
        assert_eq!(others[0].says(), "Keeps 528 here");
    }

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
