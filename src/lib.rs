//! Turn a video or animation into a GitHub contribution graph animation.
//!
//! This library is the inside of the `gif-to-contribution` command and is
//! not a stable interface: it can change in any release. The supported
//! interfaces are the command line and the GitHub Action.
//!
//! Pipeline:
//! 1. [`source::decode`] reads frames into a [`clip::CellClip`]: a few
//!    values per cell (grey, lightness, opacity), whatever the input size.
//! 2. [`mapping::normalize`] picks and fits one value per cell, giving a
//!    theme-independent [`clip::Animation`].
//! 3. [`mapping::quantize`] turns it into a [`render::Levels`] (a level 0-4
//!    per cell) for one [`theme::Theme`].
//! 4. [`encode::encode`] writes SVG, WebP or GIF.

pub mod clip;
pub mod encode;
pub mod mapping;
pub mod render;
pub mod source;
pub mod theme;
