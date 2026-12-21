//! SVG icons (`assets/icons/`, Hugeicons like the web editor), embedded in
//! the binary and served to GPUI's `svg()` element. GPUI draws an SVG as a
//! mask tinted with the element's text colour, so icons follow the theme.

use std::borrow::Cow;

use gpui::{AssetSource, Div, ElementId, Hsla, SharedString, Stateful, Svg, Window, div, prelude::*, px, svg};

use crate::theme::ActiveTheme;

macro_rules! icons {
    ($($variant:ident => $file:literal),* $(,)?) => {
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        pub(crate) enum Icon {
            $($variant,)*
        }

        impl Icon {
            pub(crate) fn path(self) -> &'static str {
                match self {
                    $(Icon::$variant => concat!("icons/", $file, ".svg"),)*
                }
            }
        }

        const FILES: &[(&str, &[u8])] = &[
            $((concat!("icons/", $file, ".svg"), include_bytes!(concat!("../../assets/icons/", $file, ".svg"))),)*
        ];
    };
}

icons! {
    Play => "play",
    Pause => "pause",
    SkipStart => "skip-start",
    SkipEnd => "skip-end",
    FrameBack => "frame-back",
    FrameForward => "frame-forward",
    Close => "close",
    Check => "check",
    ChevronDown => "chevron-down",
    ArrowUp => "arrow-up",
    ArrowDown => "arrow-down",
    Sort => "sort",
    List => "list",
    Grid => "grid",
    Music => "music",
    Image => "image",
    Select => "select",
    Razor => "razor",
    SplitLeft => "split-left",
    SplitRight => "split-right",
    Duplicate => "duplicate",
    Delete => "delete",
    Bookmark => "bookmark",
    Magnet => "magnet",
    Ripple => "ripple",
    Link => "link",
    Unlink => "unlink",
    ZoomIn => "zoom-in",
    ZoomOut => "zoom-out",
    Plus => "plus",
    Lock => "lock",
    Unlock => "unlock",
    View => "view",
    ViewOff => "view-off",
    Undo => "undo",
    Redo => "redo",
    Keyframe => "keyframe",
    KeyframeFilled => "keyframe-filled",
    FolderAdd => "folder-add",
    Upload => "upload",
    Guides => "guides",
}

/// Serves the embedded icons to GPUI.
pub(crate) struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(FILES.iter().find(|(name, _)| *name == path).map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(FILES.iter().filter(|(name, _)| name.starts_with(path)).map(|(name, _)| SharedString::from(*name)).collect())
    }
}

/// An icon `size` pixels square in `color`.
pub(crate) fn icon(icon: Icon, size: f32, color: Hsla) -> Svg {
    svg().path(icon.path()).size(px(size)).flex_none().text_color(color)
}

/// Toolbar buttons are ghosts: no fill until hovered, a soft fill when on.
fn colors_for(active: bool, window: &Window) -> (Hsla, Hsla, Hsla) {
    let colors = window.theme().colors;
    if active {
        (colors.foreground.opacity(0.14), colors.foreground, colors.foreground.opacity(0.18))
    } else {
        (colors.foreground.opacity(0.0), colors.muted_foreground, colors.foreground.opacity(0.08))
    }
}

fn base(id: impl Into<ElementId>, active: bool, window: &Window) -> (Stateful<Div>, Hsla) {
    let (bg, fg, hover) = colors_for(active, window);
    let hover_fg = window.theme().colors.foreground;
    let element = div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .gap(px(5.))
        .h(px(26.))
        .rounded(px(6.))
        .text_xs()
        .bg(bg)
        .text_color(fg)
        .cursor_pointer()
        .hover(move |style| style.bg(hover).text_color(hover_fg));
    (element, fg)
}

/// A ghost button with a short text label (S/M/L, Fit).
pub(crate) fn base_text_button(id: impl Into<ElementId>, label: impl Into<SharedString>, active: bool, window: &Window) -> Stateful<Div> {
    let (element, _) = base(id, active, window);
    element.min_w(px(26.)).px(px(7.)).child(label.into())
}

/// A filled button with an icon, for the main action of a panel.
pub(crate) fn primary_icon_label_button(id: impl Into<ElementId>, glyph: Icon, label: impl Into<SharedString>, window: &Window) -> Stateful<Div> {
    let colors = window.theme().colors;
    let (fg, hover) = (colors.primary_foreground, colors.primary.opacity(0.88));
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .gap(px(5.))
        .h(px(28.))
        .px(px(10.))
        .rounded(px(6.))
        .text_xs()
        .font_weight(gpui::FontWeight::MEDIUM)
        .bg(colors.primary)
        .text_color(fg)
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .child(icon(glyph, 14.0, fg))
        .child(label.into())
}

/// An icon-only toolbar button that names itself on hover.
pub(crate) fn tool_button(id: impl Into<ElementId>, glyph: Icon, tip: impl Into<SharedString>, active: bool, window: &Window) -> Stateful<Div> {
    icon_button(id, glyph, active, window).tooltip(super::motion::tooltip(tip))
}

/// A square button showing only an icon.
pub(crate) fn icon_button(id: impl Into<ElementId>, glyph: Icon, active: bool, window: &Window) -> Stateful<Div> {
    let (element, fg) = base(id, active, window);
    element.w(px(26.)).flex_none().child(icon(glyph, 15.0, fg))
}

/// A button with an icon before its label.
pub(crate) fn icon_label_button(id: impl Into<ElementId>, glyph: Icon, label: impl Into<SharedString>, active: bool, window: &Window) -> Stateful<Div> {
    let (element, fg) = base(id, active, window);
    element.px(px(8.)).child(icon(glyph, 14.0, fg)).child(label.into())
}

/// A button that opens a menu: its label, then a chevron.
pub(crate) fn dropdown_button(id: impl Into<ElementId>, label: impl Into<SharedString>, window: &Window) -> Stateful<Div> {
    let (element, fg) = base(id, false, window);
    element.px(px(8.)).child(div().flex_1().min_w(px(0.)).overflow_hidden().whitespace_nowrap().child(label.into())).child(icon(Icon::ChevronDown, 12.0, fg))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_is_embedded_svg() {
        assert_eq!(Assets.list("icons/").unwrap().len(), FILES.len());
        for (name, bytes) in FILES {
            let text = std::str::from_utf8(bytes).unwrap();
            assert!(text.starts_with("<svg") && text.contains("viewBox=\"0 0 24 24\""), "{name}");
            assert!(Assets.load(name).unwrap().is_some());
        }
        assert!(Assets.load(Icon::Play.path()).unwrap().is_some());
        assert!(Assets.load("icons/missing.svg").unwrap().is_none());
    }
}
