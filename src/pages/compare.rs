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
    let first = store.report(|r| {
        let group = r.groups.get(group)?;
        let file = r.files.get(*group.files.first()?)?;
        Some((
            group.level,
            group.files.len(),
            file.kind(),
            file.rel.clone(),
        ))
    });
    let (name, what) = match first.flatten() {
        Some((level, copies, kind, rel)) => {
            let what = match (level, kind) {
                (MatchLevel::Identical, _) => "Identical",
                (MatchLevel::Resaved, MediaKind::Photo) => "Same picture",
                (MatchLevel::Resaved, MediaKind::Video) => "Same video",
                (MatchLevel::Similar, _) => "Similar shots",
            };
            let stem = rel.file_stem().unwrap_or_default().to_string_lossy();
            let what = format!("{what}, {copies} copies");
            (stem.into_owned(), what)
        }
        None => Default::default(),
    };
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
