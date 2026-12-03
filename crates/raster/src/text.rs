//! Text layout and rendering. TODO: being ported.

use editor::MaskParams;
use tiny_skia::Pixmap;

/// Renders a text mask's glyphs (white, opaque) into a `width` x `height`
/// element-space pixmap (`masks/definitions/text.ts`).
pub fn render_text_mask(_params: &MaskParams, width: u32, height: u32) -> Pixmap {
    Pixmap::new(width.max(1), height.max(1)).expect("non-zero size")
}
