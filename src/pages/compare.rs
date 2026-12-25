use dupe_core::{MatchLevel, MediaKind};
use nsh_core::prelude::*;

use super::back_button;
use crate::{store::store, ui::*};

/// The width of the panel with the table of rules.
const DETAILS_WIDTH: f32 = 440.0;

/// The props of [`Compare`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct CompareProps {
    /// The group's index in the report. Read once: another group is another page.
    pub group: Prop<u32>,
}

/// One group's copies, side by side.
#[component]
pub fn Compare(props: CompareProps) -> impl IntoElement {
    let store = store();
    let group = props.group.get_untracked() as usize;
    let about = store.report(|r| {
        let group = r.groups.get(group)?;
        let names = group.files.iter().filter_map(|f| {
            let stem = r.files.get(*f)?.rel.file_stem()?;
            Some(stem.to_string_lossy().into_owned())
        });
        let kind = r.files.get(*group.files.first()?)?.kind();
        let what = match (group.level, kind) {
            (MatchLevel::Identical, _) => "Identical",
            (MatchLevel::Resaved, MediaKind::Photo) => "Same picture",
            (MatchLevel::Resaved, MediaKind::Video) => "Same video",
            (MatchLevel::Similar, _) => "Similar shots",
        };
        // The shortest name is the one without a copy mark.
        let name = names.min_by_key(String::len)?;
        Some((name, format!("{what}, {} copies", group.files.len())))
    });
    let (name, what) = about.flatten().unwrap_or_default();
    page(
        header_bar()
            .child(back_button(store, "All groups"))
            .child(title(name))
            .child(text(what).flex_none().text_color(muted)),
        view()
            .flex_1()
            .flex_row()
            .child(view().flex_1().min_w(px(0.0)))
            .child(
                view()
                    .w(px(DETAILS_WIDTH))
                    .flex_none()
                    .bg(panel)
                    .border_l_1()
                    .border_color(line),
            ),
        None,
    )
}
