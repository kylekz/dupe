//! The app's colors, corner radii, type and motion, read from `theme.json`.
//!
//! Colors are functions, so a style takes them by name and follows the
//! appearance: `view().bg(panel).text_color(ink)`.

use nsh_base::theme;
use nsh_core::{element::StyleRefinement, prelude::*};

macro_rules! colors {
    ($( $(#[$doc:meta])* $name:ident = $token:literal; )*) => {
        $(
            $(#[$doc])*
            pub fn $name() -> AdaptiveColor {
                theme().color($token).unwrap_or(AdaptiveColor::TRANSPARENT)
            }
        )*
        #[cfg(test)]
        const COLORS: &[&str] = &[$($token),*];
    };
}

macro_rules! radii {
    ($( $(#[$doc:meta])* $name:ident = $token:literal; )*) => {
        $(
            $(#[$doc])*
            pub fn $name() -> Length {
                px(theme().number($token).unwrap_or(0.0)).into()
            }
        )*
        #[cfg(test)]
        const RADII: &[&str] = &[$($token),*];
    };
}

colors! {
    /// The window behind everything.
    ground = "background";
    /// Headers, footers, side panels, cards, popovers.
    panel = "card";
    /// Outlined buttons and text fields.
    raise = "secondary";
    raise_hover = "secondary-hover";
    raise_press = "secondary-press";
    /// Text and icons.
    ink = "foreground";
    /// Secondary text, and the edges of controls.
    muted = "muted-foreground";
    /// Dividers and quiet borders.
    line = "border";
    /// The one main action on a screen, and what is on.
    primary = "primary";
    primary_hover = "primary-hover";
    primary_press = "primary-press";
    /// Text on [`primary`].
    inverse = "primary-foreground";
    /// The see-through hover of things with no surface of their own.
    wash = "accent";
    wash_press = "accent-press";
    /// The keyboard's focus ring.
    ring = "ring";
    /// Errors only.
    danger = "destructive";
    /// The black strips that hold pictures, dark in both appearances.
    strip = "strip";
    on_strip = "strip-foreground";
    strip_muted = "strip-muted";
    /// Errors on a strip, which is dark in both appearances.
    strip_danger = "strip-destructive";
    /// Buttons on a strip.
    strip_raise = "strip-raise";
    strip_raise_hover = "strip-raise-hover";
    strip_raise_press = "strip-raise-press";
    /// The dashed outline where a moved file was.
    strip_line = "strip-line";
    /// Empty places for pictures, fading out.
    strip_slot = "strip-slot";
    strip_slot_2 = "strip-slot-2";
    strip_slot_3 = "strip-slot-3";
    /// Labels over a picture.
    badge_ground = "badge";
    on_badge = "badge-foreground";
    badge_muted = "badge-muted";
    /// Yellow: this file is kept. Never for anything else.
    keep = "keep";
    on_keep = "keep-foreground";
    /// The compare slider's handle and line, over pictures.
    handle = "handle";
    on_handle = "handle-foreground";
    /// Behind a dialog.
    scrim = "scrim";
    /// Under popovers and dialogs.
    shadow = "shadow";
}

radii! {
    /// 6: buttons, filters, fields.
    radius_control = "radius";
    /// 7: the large buttons of a footer.
    radius_large = "radius-large";
    /// 8: cards and tables.
    radius_card = "radius-card";
    /// 9: popovers and dialogs.
    radius_popover = "radius-popover";
    /// 5: the black strips and the buttons on them.
    radius_strip = "radius-strip";
    /// 3: badges over pictures.
    radius_badge = "radius-badge";
    /// 2: pictures.
    radius_picture = "radius-picture";
}

/// Milliseconds: a hover, a color.
pub const INSTANT: f32 = 120.0;
/// Milliseconds: a press, a switch.
pub const FAST: f32 = 180.0;
/// Milliseconds: something moving into place, a popup.
pub const BASE: f32 = 240.0;
/// Milliseconds: the keep ring drawing itself.
pub const DRAW: f32 = 450.0;

/// The app's type sizes, for a text or for a view whose texts take them.
pub trait Type: Styled {
    /// 34, semibold: the question or the count at the top of a page.
    fn type_display(self) -> Self {
        self.text_size(px(34.0))
            .line_height(px(39.0))
            .font_weight(FontWeight::SEMIBOLD)
            .letter_spacing(px(-0.68))
    }

    /// 28, bold: the size at the left of a footer.
    fn type_total(self) -> Self {
        self.text_size(px(28.0))
            .line_height(px(38.0))
            .font_weight(FontWeight::BOLD)
            .letter_spacing(px(-0.56))
            .tabular_nums()
    }

    /// 20, semibold: the folder a scan is of.
    fn type_large(self) -> Self {
        self.text_size(px(20.0))
            .line_height(px(28.0))
            .font_weight(FontWeight::SEMIBOLD)
    }

    /// 19, semibold: the heading of a section.
    fn type_heading(self) -> Self {
        self.text_size(px(19.0))
            .line_height(px(26.0))
            .font_weight(FontWeight::SEMIBOLD)
            .letter_spacing(px(-0.19))
    }

    /// 17, bold: the title in a header.
    fn type_title(self) -> Self {
        self.text_size(px(17.0))
            .line_height(px(23.0))
            .font_weight(FontWeight::BOLD)
    }

    /// 16, semibold: the heading of a card, a popover, a list of options.
    fn type_subheading(self) -> Self {
        self.text_size(px(16.0))
            .line_height(px(22.0))
            .font_weight(FontWeight::SEMIBOLD)
    }

    /// 14: everything else.
    fn type_body(self) -> Self {
        self.text_size(px(14.0)).line_height(px(19.0))
    }

    /// 13: notes and the text on strips.
    fn type_small(self) -> Self {
        self.text_size(px(13.0)).line_height(px(18.0))
    }

    /// 12.5: the lines under a name, and badges.
    fn type_caption(self) -> Self {
        self.text_size(px(12.5)).line_height(px(16.0))
    }

    fn medium(self) -> Self {
        self.font_weight(FontWeight::MEDIUM)
    }

    fn semibold(self) -> Self {
        self.font_weight(FontWeight::SEMIBOLD)
    }
}

impl<S: Styled> Type for S {}

/// A text that is there only while it says something. `look` styles it. An
/// element with nothing in it still takes its gap in a row, and Wine's text
/// layout crashes on it.
pub fn text_if_any(
    content: impl Fn() -> SharedString + 'static,
    look: impl Fn(Text) -> Text + 'static,
) -> impl IntoElement {
    let content = computed(content);
    when(
        move || !content.with(|c| c.is_empty()),
        move || look(text(move || or_blank(content.get()))),
    )
}

/// `text`, or a space for one that has nothing to say on its way out: never
/// an empty text element (see [`text_if_any`]).
pub fn or_blank(text: SharedString) -> SharedString {
    if text.is_empty() { " ".into() } else { text }
}

/// The focus ring, the same on everything: for `.focus_visible(focus_ring)`.
pub fn focus_ring(s: StyleRefinement) -> StyleRefinement {
    s.outline(px(2.0))
        .outline_offset(px(2.0))
        .outline_color(ring)
}

/// What gives a little when pressed, for `.active(pressed)`; still with
/// reduced motion.
pub fn pressed(s: StyleRefinement) -> StyleRefinement {
    s.scale(move || if reduce_motion() { 1.0_f32 } else { 0.97 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_json_has_every_token() {
        let tokens = nsh_base::tokens_of(Some(crate::THEME)).expect("theme.json parses");
        for name in COLORS {
            assert!(tokens.color(name).is_some(), "color {name}");
        }
        for name in RADII {
            assert!(tokens.number(name).is_some(), "radius {name}");
        }
    }
}
