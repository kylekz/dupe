use std::sync::LazyLock;

use nsh_core::{element::ImageSrc, prelude::*};

use super::tokens::*;

/// A sunset over the sea, 480 by 320: part of the program, so it shows
/// wherever the program is.
static SEA: LazyLock<ImageSrc> = LazyLock::new(|| {
    let bytes = include_bytes!("../../assets/demo/sea.jpg");
    ImageSrc::from(format!("data:image/jpeg;base64,{}", base64(bytes)))
});

/// Which part of the sample shows: how much larger than its box it is, and
/// how far it is moved to the left and up, in parts of the box.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Framing {
    pub zoom: f32,
    pub left: f32,
    pub up: f32,
}

impl Framing {
    /// All of it.
    pub const WHOLE: Self = Self {
        zoom: 1.0,
        left: 0.0,
        up: 0.0,
    };
}

/// The width of an [`OptionCard`](super::OptionCard)'s strip in the design.
const STRIP: f32 = 325.0;

/// A sample picture for an [`OptionCard`](super::OptionCard)'s strip, 3 by 2:
/// `width` points wide, or less where the card is narrower than the design's.
pub fn sample_picture(width: f32, framing: Framing) -> View {
    view()
        .relative()
        .w(relative(width / STRIP))
        .max_w(px(width))
        .aspect_ratio(1.5)
        .overflow_hidden()
        .rounded(radius_picture)
        .accessibility_elements_hidden(true)
        .child(
            image(SEA.clone())
                .absolute()
                .left(relative(-framing.left))
                .top(relative(-framing.up))
                .w(relative(framing.zoom))
                .h(relative(framing.zoom)),
        )
}

fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for three in bytes.chunks(3) {
        let all =
            three.iter().fold(0, |all, b| all << 8 | u32::from(*b)) << (8 * (3 - three.len()));
        for digit in 0..4 {
            out.push(if digit <= three.len() {
                DIGITS[(all >> (18 - 6 * digit)) as usize & 63] as char
            } else {
                '='
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::base64;

    #[test]
    fn base64_has_its_padding() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64(&[0xff, 0xfe, 0xfd]), "//79");
    }
}
