//! Small styled building blocks shared by the panels.

use gpui::{AnyElement, Div, ElementId, Hsla, SharedString, Stateful, Window, div, prelude::*, px};

use crate::theme::ActiveTheme;

fn styled_button(id: impl Into<ElementId>, label: impl Into<SharedString>, bg: Hsla, fg: Hsla, hover: Hsla) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .gap(px(4.))
        .h(px(24.))
        .px(px(8.))
        .rounded(px(4.))
        .text_xs()
        .bg(bg)
        .text_color(fg)
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .child(label.into())
}

/// A compact clickable button; callers attach `on_click`.
pub(crate) fn button(id: impl Into<ElementId>, label: impl Into<SharedString>, window: &Window) -> Stateful<Div> {
    let colors = window.theme().colors;
    styled_button(id, label, colors.secondary, colors.secondary_foreground, colors.accent)
}

pub(crate) fn primary_button(id: impl Into<ElementId>, label: impl Into<SharedString>, window: &Window) -> Stateful<Div> {
    let colors = window.theme().colors;
    styled_button(id, label, colors.primary, colors.primary_foreground, colors.primary.opacity(0.85))
}

/// A toggle-like button that shows `active`.
pub(crate) fn toggle_button(id: impl Into<ElementId>, label: impl Into<SharedString>, active: bool, window: &Window) -> Stateful<Div> {
    if active { primary_button(id, label, window) } else { button(id, label, window) }
}

pub(crate) fn icon_button(id: impl Into<ElementId>, glyph: impl Into<SharedString>, active: bool, window: &Window) -> Stateful<Div> {
    toggle_button(id, glyph, active, window).w(px(26.)).px(px(0.))
}

pub(crate) fn section(title: impl Into<SharedString>, window: &Window) -> Div {
    let colors = window.theme().colors;
    div().flex().flex_col().gap(px(6.)).px(px(12.)).py(px(10.)).border_b_1().border_color(colors.border).child(
        div().text_xs().font_weight(gpui::FontWeight::SEMIBOLD).text_color(colors.muted_foreground).child(title.into()),
    )
}

/// A label on the left, controls on the right.
pub(crate) fn row(label: impl Into<SharedString>, window: &Window) -> Div {
    let colors = window.theme().colors;
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .min_h(px(26.))
        .child(div().w(px(84.)).flex_none().text_xs().text_color(colors.muted_foreground).child(label.into()))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeyState {
    /// Not animated.
    Static,
    /// Animated, but no keyframe at the playhead.
    Animated,
    /// A keyframe sits at the playhead.
    OnKey,
}

/// The diamond that adds/removes a keyframe at the playhead
/// (`keyframe-toggle.tsx`).
pub(crate) fn keyframe_toggle(id: impl Into<ElementId>, state: KeyState, window: &Window) -> Stateful<Div> {
    let colors = window.theme().colors;
    let (glyph, color) = match state {
        KeyState::Static => ("◇", colors.muted_foreground),
        KeyState::Animated => ("◈", colors.chart_2),
        KeyState::OnKey => ("◆", colors.chart_1),
    };
    div()
        .id(id)
        .w(px(18.))
        .h(px(18.))
        .flex()
        .items_center()
        .justify_center()
        .flex_none()
        .rounded(px(3.))
        .text_size(px(12.))
        .text_color(color)
        .cursor_pointer()
        .hover(move |style| style.bg(colors.accent))
        .child(glyph)
}

pub(crate) fn color_swatch(id: impl Into<ElementId>, color: Hsla, selected: bool, window: &Window) -> Stateful<Div> {
    let colors = window.theme().colors;
    div()
        .id(id)
        .w(px(18.))
        .h(px(18.))
        .rounded(px(3.))
        .bg(color)
        .border_1()
        .border_color(if selected { colors.ring } else { colors.border })
        .cursor_pointer()
}

pub(crate) fn css_to_hsla(css: &str) -> Hsla {
    let [r, g, b, a] = editor::color::parse_rgba8(css, [0, 0, 0, 255]);
    gpui::Rgba { r: r as f32 / 255.0, g: g as f32 / 255.0, b: b as f32 / 255.0, a: a as f32 / 255.0 }.into()
}

pub(crate) fn muted_text(text: impl Into<SharedString>, window: &Window) -> AnyElement {
    let colors = window.theme().colors;
    div().text_xs().text_color(colors.muted_foreground).child(text.into()).into_any_element()
}

/// Formats seconds as m:ss.ff (frames) for the timecode display.
pub(crate) fn timecode(time: editor::MediaTime, fps: editor::FrameRate) -> String {
    // Count whole frames so float error never shows frame 90 as 89.
    let rate = fps.as_f64().unwrap_or(30.0);
    let frame = time.to_frame_round(fps).unwrap_or(0).max(0) as f64;
    let per_second = rate.round().max(1.0);
    let whole = (frame / rate).floor() as u64;
    let frames = (frame - (whole as f64 * rate)).round().min(per_second - 1.0).max(0.0) as u64;
    let (h, m, s) = (whole / 3600, (whole / 60) % 60, whole % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}:{frames:02}") } else { format!("{m:02}:{s:02}:{frames:02}") }
}


pub(crate) fn format_number(value: f64, step: f64) -> String {
    let decimals = if step >= 1.0 { 0 } else if step >= 0.1 { 1 } else if step >= 0.01 { 2 } else { 3 };
    let text = format!("{value:.decimals$}");
    if text == "-0" { "0".into() } else { text }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timecode_counts_frames() {
        let fps = editor::FrameRate::FPS_30;
        assert_eq!(timecode(editor::MediaTime::from_frame(91, fps).unwrap(), fps), "00:03:01");
        assert_eq!(timecode(editor::MediaTime::from_frame(90, fps).unwrap(), fps), "00:03:00");
        assert_eq!(timecode(editor::secs(3725.5), fps), "1:02:05:15");
    }
}
