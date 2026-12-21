//! Motion: short enter animations and tooltips.
//!
//! GPUI animates an element from the moment it first appears (its
//! animation state lives under its id), so every helper here plays once
//! when its element mounts. Give the animation an id that changes with the
//! content (a tab, a selection, a message number) to replay it.

use std::time::Duration;

use gpui::{Animation, AnimationExt, AnyView, App, ElementId, IntoElement, SharedString, Styled, Window, div, prelude::*, px};

use crate::theme::ActiveTheme;

pub(crate) const FAST: Duration = Duration::from_millis(120);
pub(crate) const BASE: Duration = Duration::from_millis(180);

/// Cubic ease-out: quick start, soft landing.
pub(crate) fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

pub(crate) fn lerp(from: f32, to: f32, t: f32) -> f32 {
    from + (to - from) * t
}

fn animation(duration: Duration) -> Animation {
    Animation::new(duration).with_easing(ease_out)
}

/// Fades in.
pub(crate) fn fade_in<E: IntoElement + Styled + 'static>(element: E, id: impl Into<ElementId>, duration: Duration) -> impl IntoElement {
    element.with_animation(id, animation(duration), |element, t| element.opacity(t))
}

/// Fades in while sliding `distance` pixels up into place. The element is
/// offset relative to its layout position, so it doesn't move neighbours.
pub(crate) fn rise_in<E: IntoElement + Styled + 'static>(element: E, id: impl Into<ElementId>, distance: f32, duration: Duration) -> impl IntoElement {
    element.with_animation(id, animation(duration), move |element, t| element.relative().top(px(distance * (1.0 - t))).opacity(t))
}

/// A small label shown while hovering a control.
pub(crate) struct Tooltip {
    text: SharedString,
}

impl Render for Tooltip {
    fn render(&mut self, window: &mut Window, _cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let colors = window.theme().colors;
        let bubble = div()
            .px(px(7.))
            .py(px(3.))
            .rounded(px(5.))
            .bg(colors.popover)
            .border_1()
            .border_color(colors.border)
            .shadow_md()
            .text_xs()
            .text_color(colors.popover_foreground)
            .font_family(".SystemUIFont")
            .child(self.text.clone());
        // Tooltips sit a little below the cursor.
        div().pl(px(10.)).pt(px(14.)).child(rise_in(bubble, "tooltip", 3.0, FAST))
    }
}

/// A builder for `.tooltip(…)`.
pub(crate) fn tooltip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_, cx| cx.new(|_| Tooltip { text: text.clone() }).into()
}
