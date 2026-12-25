//! dupe's own controls, on the behavior of `nsh_base`. Pages build from
//! these and add layout only: no colors, sizes or radii of their own.
//! See `README.md` in this folder.

mod bars;
mod button;
mod choice;
mod icon;
mod input;
mod overlay;
mod picture;
mod press;
mod progress;
mod rows;
mod sample;
mod segmented;
mod tokens;

pub use bars::*;
pub use button::*;
pub use choice::*;
pub use icon::*;
pub use input::*;
pub use overlay::*;
pub use picture::*;
pub use press::*;
pub use progress::*;
pub use rows::*;
pub use sample::*;
pub use segmented::*;
pub use tokens::*;
