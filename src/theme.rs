//! The two-value world: pure black ground, white ink, and two white
//! transparencies for secondary text and inner rules. No hue, no grey fill.

use gpui::{Rgba, rgb, rgba};

pub const FONT: &str = "JetBrains Mono";

pub fn ink() -> Rgba {
    rgb(0xffffff)
}
pub fn ground() -> Rgba {
    rgb(0x000000)
}
/// Secondary text: white at 62%.
pub fn dim() -> Rgba {
    rgba(0xffffff9e)
}
/// Inner dividers: white at 22%.
pub fn rule() -> Rgba {
    rgba(0xffffff38)
}
/// Inert hatch for aggregate tiles: white at 45%.
pub fn inert() -> Rgba {
    rgba(0xffffff73)
}
