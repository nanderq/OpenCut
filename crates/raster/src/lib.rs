//! CPU rasterising for everything the compositor gets as a texture but that
//! isn't decoded media: text, graphics, stickers and mask shapes. Ported
//! from the Canvas 2D code in the web editor (`apps/web/src/graphics/`,
//! `masks/`, `stickers/`, `text/`, `services/renderer/nodes/`).
//!
//! Every function returns a premultiplied RGBA `tiny_skia::Pixmap`.

pub mod gradients;
pub mod graphics;
pub mod masks;
pub mod stickers;
pub mod text;

pub use tiny_skia;
