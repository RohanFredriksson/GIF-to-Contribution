//! Turn a video or animation into a GitHub contribution graph animation.
//!
//! Pipeline: [`source::decode`] reads frames into a [`clip::LumaClip`] (a
//! brightness value per cell), [`clip::quantize`] turns it into a
//! theme-independent [`clip::Animation`] of brightness bins, and
//! [`encode::encode`] writes SVG, WebP or GIF for a [`theme::Theme`].

pub mod clip;
pub mod encode;
pub mod render;
pub mod source;
pub mod theme;
