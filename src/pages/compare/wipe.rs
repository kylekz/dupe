//! Where the pictures lie in their box: the line between them, the zoom and
//! the spot looked at.

use dupe_core::FileId;
use nsh_core::prelude::*;

use super::facts::Facts;

/// How large the pictures show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Zoom {
    /// All of the picture.
    #[default]
    Fit,
    /// Two of the screen's pixels for one of the sharper copy.
    Twice,
    Four,
}

impl Zoom {
    pub const ALL: [Self; 3] = [Self::Fit, Self::Twice, Self::Four];

    pub fn label(self) -> &'static str {
        match self {
            Self::Fit => "Fit",
            Self::Twice => "2×",
            Self::Four => "4×",
        }
    }

    fn times(self) -> Option<f32> {
        match self {
            Self::Fit => None,
            Self::Twice => Some(2.0),
            Self::Four => Some(4.0),
        }
    }

    fn step(self, by: i32) -> Self {
        let at = Self::ALL.iter().position(|z| *z == self).unwrap_or(0) as i32;
        Self::ALL[(at + by).clamp(0, 2) as usize]
    }
}

/// How the pair shows. It stays while the user goes from group to group.
#[derive(Clone, Copy)]
pub struct Wipe {
    /// Where the line is, from 0 at the left to 100.
    pub at: Signal<f64>,
    pub zoom: Signal<Zoom>,
    /// The spot of the picture in the middle of the box, from 0 to 1.
    centre: Signal<(f32, f32)>,
    /// The box the pictures are in.
    pub room: Signal<Size<Points>>,
    /// The size of the sharper copy, in pixels.
    pixels: Memo<(f32, f32)>,
    pub panning: Signal<bool>,
    /// Points of a touchpad's scroll that have not made a step yet.
    rolled: Stored<f32>,
}

impl Wipe {
    pub fn new(pixels: Memo<(f32, f32)>) -> Self {
        Self {
            at: signal(50.0),
            zoom: signal(Zoom::Fit),
            centre: signal((0.5, 0.5)),
            room: signal(Size::default()),
            pixels,
            panning: signal(false),
            rolled: stored(0.0),
        }
    }

    /// Back to the middle of the picture, for another one.
    pub fn recenter(&self) {
        self.centre.set((0.5, 0.5));
    }

    /// Moves the line by one hundredth of the box.
    pub fn nudge(&self, by: f64) {
        self.at.update(|at| *at = (*at + by).clamp(0.0, 100.0));
    }

    /// Fit, 2×, 4×, and Fit again.
    pub fn cycle_zoom(&self) {
        self.zoom.update(|zoom| {
            *zoom = match *zoom {
                Zoom::Four => Zoom::Fit,
                other => other.step(1),
            }
        });
    }

    /// Looks further to the right and down, by shares of the box.
    pub fn pan_by(&self, x: f32, y: f32) {
        let room = self.room.get_untracked();
        self.move_by(-x * room.width.0, -y * room.height.0);
    }

    /// Moves the picture by this many points, no further than its edges.
    fn move_by(&self, x: f32, y: f32) {
        let frame = untracked(|| self.frame());
        self.look_at(frame.left + x, frame.top + y, frame);
    }

    /// Puts the picture's top left corner at a point of the box.
    pub fn look_at(&self, left: f32, top: f32, frame: Frame) {
        let room = self.room.get_untracked();
        let centre = |room: f32, start: f32, length: f32| {
            let half = (room / 2.0 / length).min(0.5);
            ((room / 2.0 - start) / length).clamp(half, 1.0 - half)
        };
        self.centre.set((
            centre(room.width.0, left, frame.width),
            centre(room.height.0, top, frame.height),
        ));
    }

    /// Zooms by `steps` and keeps the spot under the pointer where it is.
    fn zoom_at(&self, steps: i32, pointer: Point<Points>) {
        let before = untracked(|| self.frame());
        let zoom = self.zoom.get_untracked().step(steps);
        if zoom == self.zoom.get_untracked() {
            return;
        }
        let spot = |at: f32, start: f32, length: f32| ((at - start) / length).clamp(0.0, 1.0);
        let x = spot(pointer.x.0, before.left, before.width);
        let y = spot(pointer.y.0, before.top, before.height);
        batch(|| {
            self.zoom.set(zoom);
            let after = untracked(|| self.frame());
            self.look_at(
                pointer.x.0 - x * after.width,
                pointer.y.0 - y * after.height,
                after,
            );
        });
    }

    /// Zooms with the mouse's wheel: a notch is a step, and a touchpad's points
    /// add up to one.
    pub fn roll(&self, e: &WheelEvent) {
        let lines = match e.delta {
            WheelDelta::Lines(delta) => delta.y,
            WheelDelta::Points(delta) => delta.y.0 / 60.0,
        };
        let rolled = self.rolled.get() + lines;
        let steps = rolled.clamp(-1.0, 1.0).trunc();
        self.rolled.replace(if steps == 0.0 { rolled } else { 0.0 });
        if steps != 0.0 {
            // Away from the user is closer.
            self.zoom_at(-steps as i32, e.position);
        }
    }

    /// Where the picture is now (tracked).
    pub fn frame(&self) -> Frame {
        let room = self.room.get();
        Frame::new(
            (room.width.0, room.height.0),
            self.pixels.get(),
            self.zoom.get(),
            pixel_ratio(),
            self.centre.get(),
        )
    }

    /// The line's place in points (tracked).
    pub fn line(&self) -> f32 {
        self.room.get().width.0 * (self.at.get() / 100.0) as f32
    }

    /// The picture reaches past the box, so it can be moved (tracked).
    pub fn is_larger(&self) -> bool {
        let (room, frame) = (self.room.get(), self.frame());
        frame.width > room.width.0 + 0.5 || frame.height > room.height.0 + 0.5
    }
}

/// Where both copies are drawn, in points of the box. They share it: the
/// smaller one is scaled up to the sharper one, so each spot of the picture is
/// at one place and only the detail differs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
}

impl Frame {
    /// `pixels` is the size of the sharper copy; `ratio` how many of the
    /// screen's pixels make a point.
    fn new(
        room: (f32, f32),
        pixels: (f32, f32),
        zoom: Zoom,
        ratio: f32,
        centre: (f32, f32),
    ) -> Self {
        let pixels = (pixels.0.max(1.0), pixels.1.max(1.0));
        let ratio = ratio.max(0.1);
        let scale = match zoom.times() {
            Some(times) => times / ratio,
            // A tiny picture does not show larger than at 2×.
            None => (room.0 / pixels.0).min(room.1 / pixels.1).min(2.0 / ratio),
        };
        let (width, height) = (pixels.0 * scale, pixels.1 * scale);
        let start = |room: f32, length: f32, centre: f32| {
            if length <= room {
                (room - length) / 2.0
            } else {
                (room / 2.0 - centre * length).clamp(room - length, 0.0)
            }
        };
        Self {
            left: start(room.0, width, centre.0),
            top: start(room.1, height, centre.1),
            width,
            height,
        }
    }
}

/// The size both copies are drawn at: that of the one with more pixels.
pub fn sharper(facts: &Facts, pair: (FileId, FileId)) -> (f32, f32) {
    let sizes = [pair.0, pair.1].map(|id| facts.item(id).and_then(|item| item.size));
    let most = sizes
        .into_iter()
        .flatten()
        .filter(|(w, h)| *w > 0 && *h > 0)
        .max_by_key(|(w, h)| u64::from(*w) * u64::from(*h));
    // Of neither known: any shape will do, as each picture keeps its own in it.
    most.map_or((3000.0, 2000.0), |(w, h)| (w as f32, h as f32))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: (f32, f32) = (900.0, 800.0);

    #[test]
    fn fit_shows_all_of_the_picture_in_the_middle() {
        let frame = Frame::new(ROOM, (4032.0, 3024.0), Zoom::Fit, 1.0, (0.1, 0.9));
        assert_eq!((frame.width, frame.height), (900.0, 675.0));
        assert_eq!((frame.left, frame.top), (0.0, 62.5));
        let portrait = Frame::new(ROOM, (3024.0, 4032.0), Zoom::Fit, 1.0, (0.5, 0.5));
        assert_eq!((portrait.width, portrait.height), (600.0, 800.0));
        assert_eq!(portrait.left, 150.0);
    }

    #[test]
    fn zoom_counts_the_sharper_copys_pixels() {
        let frame = Frame::new(ROOM, (4032.0, 3024.0), Zoom::Twice, 1.0, (0.5, 0.5));
        assert_eq!((frame.width, frame.height), (8064.0, 6048.0));
        assert_eq!(frame.left, 450.0 - 4032.0);
        // On a dense screen a point is more than one of its pixels.
        let dense = Frame::new(ROOM, (4032.0, 3024.0), Zoom::Four, 2.0, (0.5, 0.5));
        assert_eq!(dense.width, 8064.0);
    }

    #[test]
    fn the_picture_never_leaves_an_edge_of_the_box_bare() {
        for centre in [(0.0, 0.0), (1.0, 1.0), (0.5, 0.0)] {
            let frame = Frame::new(ROOM, (4032.0, 3024.0), Zoom::Twice, 1.0, centre);
            assert!(frame.left <= 0.0 && frame.left + frame.width >= ROOM.0);
            assert!(frame.top <= 0.0 && frame.top + frame.height >= ROOM.1);
        }
        // One that is wide and low stays centered the other way.
        let wide = Frame::new(ROOM, (4000.0, 100.0), Zoom::Twice, 1.0, (0.0, 0.0));
        assert_eq!((wide.left, wide.top), (0.0, 300.0));
    }

    #[test]
    fn a_tiny_picture_gets_no_smaller_by_zooming_in() {
        let width = |zoom| Frame::new(ROOM, (120.0, 90.0), zoom, 1.0, (0.5, 0.5)).width;
        assert_eq!(width(Zoom::Fit), 240.0);
        assert_eq!(width(Zoom::Twice), 240.0);
        assert_eq!(width(Zoom::Four), 480.0);
    }
}
