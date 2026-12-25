//! The app's icons, drawn from the SVG files in `assets/icons`.

use nsh_core::{element::ImageSrc, prelude::*};

macro_rules! icons {
    ($first:ident = $first_file:literal, $($name:ident = $file:literal,)*) => {
        /// An icon in `assets/icons`.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Default, PropEnum)]
        pub enum IconName {
            #[default]
            $first,
            $($name,)*
        }

        impl IconName {
            pub const ALL: &[Self] = &[Self::$first, $(Self::$name,)*];

            fn markup(self) -> &'static str {
                match self {
                    Self::$first => include_str!(concat!("../../assets/icons/", $first_file, ".svg")),
                    $(Self::$name => include_str!(concat!("../../assets/icons/", $file, ".svg")),)*
                }
            }
        }
    };
}

icons! {
    Trash = "trash",
    Folder = "folder",
    ChevronLeft = "chevron-left",
    ChevronRight = "chevron-right",
    ChevronUp = "chevron-up",
    ChevronDown = "chevron-down",
    Wipe = "wipe",
    Check = "check",
    Close = "close",
    Warning = "warning",
    PictureOff = "picture-off",
    Film = "film",
    Play = "play",
}

/// `name` drawn `size` points square in the text color around it. It says
/// nothing to a screen reader: the control it is in has the label.
pub fn icon(name: IconName, size: f32) -> impl IntoElement {
    svg(ImageSrc::svg_markup(name.markup()))
        .size(px(size))
        .flex_none()
        .accessibility_elements_hidden(true)
}
