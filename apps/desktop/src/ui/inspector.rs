//! The properties panel (`components/editor/panels/properties/`): transform,
//! blending, audio, speed, text, graphic params, masks, effects and
//! keyframes for the selected element.

use editor::animation::{self, AnimValue, Interpolation};
use editor::params::{ParamDef, ParamKind};
use editor::timeline::ElementRef;
use editor::*;
use editor::Element;
use gpui::{AnyElement, Context, Div, SharedString, Window, div, prelude::*, px};

use super::widgets::{KeyState, button, color_swatch, css_to_hsla, format_number, keyframe_toggle, muted_text, row, section, toggle_button};
use super::{MenuEntry, Workspace};
use super::icons::{self, Icon};
use crate::theme::ActiveTheme;

const SWATCHES: [&str; 10] = ["#ffffff", "#000000", "#ff3b30", "#ff9500", "#ffcc00", "#34c759", "#00c7be", "#007aff", "#af52de", "#ff2d55"];

fn key_state(element: &Element, path: &str, local: MediaTime) -> KeyState {
    let keys = animation::keyframes_of(element.animations.as_ref(), path);
    if keys.is_empty() {
        KeyState::Static
    } else if keys.iter().any(|(_, t)| *t == local) {
        KeyState::OnKey
    } else {
        KeyState::Animated
    }
}

struct Ctx {
    r: ElementRef,
    element: Element,
    local: MediaTime,
    /// Advanced mode: keyframe toggles on every animatable property.
    advanced: bool,
}

impl Ctx {
    /// Simple mode shows keyframe toggles only on properties that already
    /// have keyframes.
    fn shows_keys(&self, state: KeyState) -> bool {
        self.advanced || state != KeyState::Static
    }
}

impl Ctx {
    fn number(&self, path: &str, base: f64) -> f64 {
        animation::resolve_number(self.element.animations.as_ref(), path, self.local, base)
    }
    fn color(&self, path: &str, base: &str) -> String {
        animation::resolve_color(self.element.animations.as_ref(), path, self.local, base)
    }
}

/// A number field for an animatable property, with its keyframe toggle and
/// (on a keyframe) an easing picker.
#[allow(clippy::too_many_arguments)]
fn animated_number(this: &mut Workspace, c: &Ctx, label: &str, path: &str, value: f64, step: f64, display: f64, window: &mut Window, cx: &mut Context<Workspace>) -> Div {
    let r = c.r.clone();
    let path_owned = path.to_string();
    let key = format!("{}:{path}", c.r.element_id);
    let field = this.text_field(&key, &format_number(value * display, step * display), "", window, cx, move |this, text, _, cx| {
        if let Ok(number) = text.trim().trim_end_matches('%').parse::<f64>() {
            let r = r.clone();
            let path = path_owned.clone();
            this.editor.update(cx, |editor, cx| editor.set_property(&r, &path, AnimValue::Number(number / display), cx));
        }
    });
    let state = key_state(&c.element, path, c.local);
    let r = c.r.clone();
    let path_owned = path.to_string();
    let mut out = row(label.to_string(), window).child(div().flex_1().child(field)).when(c.shows_keys(state), |d| {
        d.child(keyframe_toggle(SharedString::from(format!("kf-{key}")), state, window).on_click(cx.listener(move |this, _, _, cx| {
            let (r, path) = (r.clone(), path_owned.clone());
            this.editor.update(cx, |editor, cx| editor.toggle_keyframe(&r, &path, cx));
        })))
    });
    if state == KeyState::OnKey {
        out = out.child(easing_button(c, path, window, cx));
    }
    out
}

fn easing_button(c: &Ctx, path: &str, window: &mut Window, cx: &mut Context<Workspace>) -> AnyElement {
    let Some(animation::Channel::Scalar { keys, .. }) = animation::primary_channel(c.element.animations.as_ref(), path) else {
        return div().into_any_element();
    };
    let Some(key) = keys.iter().find(|k| k.time == c.local) else { return div().into_any_element() };
    let current = key.segment_to_next.interpolation();
    let label = match current {
        Interpolation::Linear => "Lin",
        Interpolation::Hold => "Hold",
        Interpolation::Bezier => "Ease",
    };
    let (r, path, key_id) = (c.r.clone(), path.to_string(), key.id.clone());
    button(SharedString::from(format!("ease-{}-{path}", c.r.element_id)), label, window)
        .w(px(40.))
        .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
            let entries = [(Interpolation::Linear, "Linear"), (Interpolation::Hold, "Hold"), (Interpolation::Bezier, "Ease (bezier)")]
                .into_iter()
                .map(|(interpolation, name)| {
                    let (r, path, key_id) = (r.clone(), path.clone(), key_id.clone());
                    MenuEntry::new(name, interpolation == current, move |this, _, cx| {
                        this.editor.update(cx, |editor, cx| editor.set_keyframe_interpolation(&r, &path, &key_id, interpolation, cx));
                    })
                })
                .collect();
            this.open_menu(event.position(), entries, cx);
        }))
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn color_row(this: &mut Workspace, c: &Ctx, label: &str, key: &str, value: &str, animated_path: Option<&str>, window: &mut Window, cx: &mut Context<Workspace>, set: impl Fn(&mut Workspace, String, &mut Context<Workspace>) + Clone + 'static) -> Div {
    let field_key = format!("{}:{key}", c.r.element_id);
    let set_field = set.clone();
    let field = this.text_field(&field_key, value, "#rrggbb", window, cx, move |this, text, _, cx| {
        if editor::color::parse_color(&text).is_some() {
            set_field(this, text, cx);
        }
    });
    let mut swatches = div().flex().gap(px(2.));
    for (index, swatch) in SWATCHES.iter().enumerate() {
        let set = set.clone();
        swatches = swatches.child(
            color_swatch(SharedString::from(format!("sw-{field_key}-{index}")), css_to_hsla(swatch), value.eq_ignore_ascii_case(swatch), window)
                .w(px(14.))
                .h(px(14.))
                .on_click(cx.listener(move |this, _, _, cx| set(this, swatch.to_string(), cx))),
        );
    }
    let mut first = row(label.to_string(), window)
        .child(color_swatch(SharedString::from(format!("cur-{field_key}")), css_to_hsla(value), false, window))
        .child(div().flex_1().child(field));
    if let Some(path) = animated_path
        && c.shows_keys(key_state(&c.element, path, c.local))
    {
        let state = key_state(&c.element, path, c.local);
        let (r, path) = (c.r.clone(), path.to_string());
        first = first.child(keyframe_toggle(SharedString::from(format!("kf-{field_key}")), state, window).on_click(cx.listener(move |this, _, _, cx| {
            let (r, path) = (r.clone(), path.clone());
            this.editor.update(cx, |editor, cx| editor.toggle_keyframe(&r, &path, cx));
        })));
    }
    div().flex().flex_col().gap(px(2.)).child(first).child(div().pl(px(90.)).child(swatches))
}

fn update(this: &mut Workspace, r: &ElementRef, label: &str, cx: &mut Context<Workspace>, f: impl FnOnce(&mut Element)) {
    let r = r.clone();
    this.editor.update(cx, |editor, cx| editor.update_element(&r, label, cx, f));
}

/// A param editor for graphics, effects and masks. `path` is the
/// animation path prefix (e.g. `params.` or `effects.<id>.params.`), when the
/// param can be keyframed.
#[allow(clippy::too_many_arguments)]
fn param_field(
    this: &mut Workspace,
    c: &Ctx,
    def: &ParamDef,
    value: Option<&ParamValue>,
    anim_prefix: Option<String>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
    set: impl Fn(&mut Workspace, ParamValue, &mut Context<Workspace>) + Clone + 'static,
) -> AnyElement {
    let key = format!("{}:param:{}:{}", c.r.element_id, anim_prefix.clone().unwrap_or_default(), def.key);
    match &def.kind {
        ParamKind::Number { default, step, display_multiplier, .. } => {
            let multiplier = display_multiplier.unwrap_or(1.0);
            let base = value.and_then(ParamValue::as_f64).unwrap_or(*default);
            if let Some(prefix) = anim_prefix {
                let path = format!("{prefix}{}", def.key);
                let current = c.number(&path, base);
                let def = def.clone();
                return animated_number_param(this, c, &def.label, &path, current, *step, multiplier, &key, window, cx).into_any_element();
            }
            let def_clone = def.clone();
            let field = this.text_field(&key, &format_number(base * multiplier, step * multiplier), "", window, cx, move |this, text, _, cx| {
                if let Ok(number) = text.trim().trim_end_matches('%').parse::<f64>() {
                    set(this, ParamValue::Number(def_clone.coerce_number(number / multiplier)), cx);
                }
            });
            row(def.label.clone(), window).child(div().flex_1().child(field)).into_any_element()
        }
        ParamKind::Boolean { default } => {
            let on = value.and_then(ParamValue::as_bool).unwrap_or(*default);
            row(def.label.clone(), window)
                .child(toggle_button(SharedString::from(format!("bool-{key}")), if on { "On" } else { "Off" }, on, window).on_click(cx.listener(move |this, _, _, cx| set(this, ParamValue::Bool(!on), cx))))
                .into_any_element()
        }
        ParamKind::Color { default } => {
            let current = value.and_then(ParamValue::as_str).unwrap_or(default).to_string();
            let set_text = move |this: &mut Workspace, text: String, cx: &mut Context<Workspace>| set(this, ParamValue::Text(text), cx);
            color_row(this, c, &def.label, &key, &current, None, window, cx, set_text).into_any_element()
        }
        ParamKind::Select { default, options } => {
            let current = value.and_then(ParamValue::as_str).unwrap_or(default).to_string();
            let label = options.iter().find(|(v, _)| *v == current).map_or(current.clone(), |(_, l)| l.clone());
            let options = options.clone();
            row(def.label.clone(), window)
                .child(icons::dropdown_button(SharedString::from(format!("select-{key}")), label.clone(), window).flex_1().on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                    let entries = options
                        .iter()
                        .map(|(value, label)| {
                            let (set, value) = (set.clone(), value.clone());
                            let checked = value == current;
                            MenuEntry::new(label.clone(), checked, move |this, _, cx| set(this, ParamValue::Text(value.clone()), cx))
                        })
                        .collect();
                    this.open_menu(event.position(), entries, cx);
                })))
                .into_any_element()
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn animated_number_param(this: &mut Workspace, c: &Ctx, label: &str, path: &str, value: f64, step: f64, multiplier: f64, key: &str, window: &mut Window, cx: &mut Context<Workspace>) -> Div {
    let r = c.r.clone();
    let path_owned = path.to_string();
    let field = this.text_field(key, &format_number(value * multiplier, step * multiplier), "", window, cx, move |this, text, _, cx| {
        if let Ok(number) = text.trim().trim_end_matches('%').parse::<f64>() {
            let (r, path) = (r.clone(), path_owned.clone());
            this.editor.update(cx, |editor, cx| editor.set_property(&r, &path, AnimValue::Number(number / multiplier), cx));
        }
    });
    let state = key_state(&c.element, path, c.local);
    let (r, path_owned) = (c.r.clone(), path.to_string());
    row(label.to_string(), window).child(div().flex_1().child(field)).when(c.shows_keys(state), |d| {
        d.child(keyframe_toggle(SharedString::from(format!("kf-{key}")), state, window).on_click(cx.listener(move |this, _, _, cx| {
            let (r, path) = (r.clone(), path_owned.clone());
            this.editor.update(cx, |editor, cx| editor.toggle_keyframe(&r, &path, cx));
        })))
    })
}

pub(super) fn add_effect(this: &mut Workspace, effect_type: &str, cx: &mut Context<Workspace>) {
    let Some(r) = this.editor.read(cx).selection.last().cloned() else { return };
    let Some(definition) = params::effect_definition(effect_type) else { return };
    let effect = Effect { id: new_id(), effect_type: effect_type.into(), params: params::default_values(&definition.params), enabled: true };
    update(this, &r, "Add effect", cx, move |element| {
        if let Some(visual) = element.visual_mut() {
            visual.effects.push(effect);
        }
    });
}

fn transform_section(this: &mut Workspace, c: &Ctx, window: &mut Window, cx: &mut Context<Workspace>) -> Div {
    let visual = c.element.visual().expect("visual");
    let t = animation::resolve_transform(c.element.animations.as_ref(), &visual.transform, c.local);
    let mut s = section("Transform", window)
        .child(animated_number(this, c, "Position X", animation::POSITION_X, t.position.x, 1.0, 1.0, window, cx))
        .child(animated_number(this, c, "Position Y", animation::POSITION_Y, t.position.y, 1.0, 1.0, window, cx));
    if this.uniform_scale {
        let r = c.r.clone();
        let key = format!("{}:scale", c.r.element_id);
        let field = this.text_field(&key, &format_number(t.scale_x * 100.0, 1.0), "", window, cx, move |this, text, _, cx| {
            if let Ok(number) = text.trim().trim_end_matches('%').parse::<f64>() {
                let r = r.clone();
                this.editor.update(cx, |editor, cx| {
                    editor.begin_gesture("Scale");
                    editor.set_property(&r, animation::SCALE_X, AnimValue::Number(number / 100.0), cx);
                    editor.set_property(&r, animation::SCALE_Y, AnimValue::Number(number / 100.0), cx);
                    editor.end_gesture();
                });
            }
        });
        let state = key_state(&c.element, animation::SCALE_X, c.local);
        let r = c.r.clone();
        s = s.child(
            row("Scale %", window)
                .child(div().flex_1().child(field))
                .child(keyframe_toggle(SharedString::from(format!("kf-{key}")), state, window).on_click(cx.listener(move |this, _, _, cx| {
                    let r = r.clone();
                    this.editor.update(cx, |editor, cx| {
                        editor.begin_gesture("Toggle keyframe");
                        editor.toggle_keyframe(&r, animation::SCALE_X, cx);
                        editor.toggle_keyframe(&r, animation::SCALE_Y, cx);
                        editor.end_gesture();
                    });
                }))),
        );
    } else {
        s = s
            .child(animated_number(this, c, "Scale X %", animation::SCALE_X, t.scale_x, 0.01, 100.0, window, cx))
            .child(animated_number(this, c, "Scale Y %", animation::SCALE_Y, t.scale_y, 0.01, 100.0, window, cx));
    }
    let uniform = this.uniform_scale;
    let r_flip = c.r.clone();
    let r_reset = c.r.clone();
    s.child(animated_number(this, c, "Rotation °", animation::ROTATE, t.rotate, 1.0, 1.0, window, cx)).child(
        div()
            .flex()
            .gap(px(4.))
            .child(toggle_button("uniform-scale", "Lock scale", uniform, window).on_click(cx.listener(|this, _, _, cx| {
                this.uniform_scale = !this.uniform_scale;
                cx.notify();
            })))
            .child(button("flip-h", "Flip H", window).on_click(cx.listener(move |this, _, _, cx| {
                update(this, &r_flip, "Flip", cx, |element| {
                    if let Some(visual) = element.visual_mut() {
                        visual.transform.scale_x = -visual.transform.scale_x;
                    }
                })
            })))
            .child(button("reset-transform", "Reset", window).on_click(cx.listener(move |this, _, _, cx| {
                update(this, &r_reset, "Reset transform", cx, |element| {
                    for path in [animation::POSITION_X, animation::POSITION_Y, animation::SCALE_X, animation::SCALE_Y, animation::ROTATE] {
                        element.animations = animation::clear_property(element.animations.as_ref(), path);
                    }
                    if let Some(visual) = element.visual_mut() {
                        visual.transform = Transform::default();
                    }
                })
            }))),
    )
}

fn blending_section(this: &mut Workspace, c: &Ctx, window: &mut Window, cx: &mut Context<Workspace>) -> Div {
    let visual = c.element.visual().expect("visual");
    let opacity = c.number(animation::OPACITY, visual.opacity);
    let mode = visual.blend_mode.unwrap_or_default();
    let r = c.r.clone();
    section("Blending", window).child(animated_number(this, c, "Opacity %", animation::OPACITY, opacity, 0.01, 100.0, window, cx)).child(
        row("Blend mode", window).child(icons::dropdown_button("blend-mode", mode.label(), window).flex_1().on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
            let entries = BlendMode::ALL
                .iter()
                .map(|candidate| {
                    let (r, candidate) = (r.clone(), *candidate);
                    MenuEntry::new(candidate.label(), candidate == mode, move |this, _, cx| {
                        update(this, &r, "Blend mode", cx, |element| {
                            if let Some(visual) = element.visual_mut() {
                                visual.blend_mode = Some(candidate);
                            }
                        })
                    })
                })
                .collect();
            this.open_menu(event.position(), entries, cx);
        }))),
    )
}

fn audio_section(this: &mut Workspace, c: &Ctx, window: &mut Window, cx: &mut Context<Workspace>) -> Div {
    let volume = c.number(animation::VOLUME, c.element.volume().unwrap_or(0.0));
    let muted = c.element.is_muted();
    let r = c.r.clone();
    let mut s = section("Audio", window).child(animated_number(this, c, "Volume dB", animation::VOLUME, volume, 0.1, 1.0, window, cx)).child(
        row("Mute", window).child(toggle_button("mute", if muted { "Muted" } else { "Audible" }, muted, window).on_click(cx.listener(move |this, _, _, cx| {
            update(this, &r, "Mute", cx, |element| element.set_muted(!muted));
        }))),
    );
    if let ElementKind::Video(video) = &c.element.kind {
        let separated = video.is_source_audio_enabled == Some(false);
        s = s.child(row("Source audio", window).child(button("source-audio", if separated { "Recover audio" } else { "Extract to track" }, window).on_click(cx.listener(|this, _, _, cx| this.editor.update(cx, |editor, cx| editor.toggle_source_audio(cx))))));
    }
    s
}

fn speed_section(this: &mut Workspace, c: &Ctx, window: &mut Window, cx: &mut Context<Workspace>) -> Div {
    let rate = retime::rate(c.element.retime());
    let pitch = retime::maintain_pitch(c.element.retime());
    let r = c.r.clone();
    let key = format!("{}:speed", c.r.element_id);
    let field = this.text_field(&key, &format_number(rate, 0.01), "", window, cx, move |this, text, _, cx| {
        if let Ok(value) = text.trim().trim_end_matches('x').parse::<f64>() {
            let r = r.clone();
            this.editor.update(cx, |editor, cx| editor.set_speed(&r, value, pitch, cx));
        }
    });
    let mut presets = div().flex().flex_wrap().gap(px(3.));
    for preset in retime::PRESETS {
        let r = c.r.clone();
        presets = presets.child(toggle_button(SharedString::from(format!("speed-{preset}")), format!("{preset}x"), (rate - preset).abs() < 1e-6, window).on_click(cx.listener(move |this, _, _, cx| {
            let r = r.clone();
            this.editor.update(cx, |editor, cx| editor.set_speed(&r, preset, pitch, cx));
        })));
    }
    let r = c.r.clone();
    section("Speed", window).child(row("Rate", window).child(div().flex_1().child(field))).child(presets).child(
        row("Pitch", window).child(toggle_button("maintain-pitch", if pitch { "Maintained" } else { "Follows speed" }, pitch, window).on_click(cx.listener(move |this, _, _, cx| {
            let r = r.clone();
            this.editor.update(cx, |editor, cx| editor.set_speed(&r, rate, !pitch, cx));
        }))),
    )
}

fn text_section(this: &mut Workspace, c: &Ctx, window: &mut Window, cx: &mut Context<Workspace>) -> Div {
    let ElementKind::Text(text) = &c.element.kind else { return div() };
    let text = text.clone();
    let r = c.r.clone();
    let content_key = format!("{}:content", c.r.element_id);
    let content = this.text_field(&content_key, &text.content.replace('\n', "\\n"), "Text (\\n for a new line)", window, cx, move |this, value, _, cx| {
        let value = value.replace("\\n", "\n");
        update(this, &r, "Edit text", cx, move |element| {
            if let ElementKind::Text(text) = &mut element.kind {
                text.content = value;
            }
            element.name = element.name.clone();
        })
    });
    let r = c.r.clone();
    let font = text.font_family.clone();
    let font_button = icons::dropdown_button("font-family", font.clone(), window).flex_1().on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
        let mut families = vec!["Arial".to_string(), "Helvetica".into(), "Times New Roman".into(), "Courier New".into(), "Georgia".into(), "Verdana".into()];
        families.extend(raster::text::font_families());
        families.dedup();
        let entries = families
            .into_iter()
            .map(|family| {
                let r = r.clone();
                let checked = family == font;
                MenuEntry::new(family.clone(), checked, move |this, _, cx| {
                    let family = family.clone();
                    update(this, &r, "Font", cx, move |element| {
                        if let ElementKind::Text(text) = &mut element.kind {
                            text.font_family = family;
                        }
                    })
                })
            })
            .collect();
        this.open_menu(event.position(), entries, cx);
    }));
    let size_key = format!("{}:font-size", c.r.element_id);
    let r = c.r.clone();
    let size = this.text_field(&size_key, &format_number(text.font_size, 0.1), "", window, cx, move |this, value, _, cx| {
        if let Ok(size) = value.trim().parse::<f64>() {
            update(this, &r, "Font size", cx, move |element| {
                if let ElementKind::Text(text) = &mut element.kind {
                    text.font_size = size.clamp(1.0, 500.0);
                }
            })
        }
    });
    let color = c.color(animation::COLOR, &text.color);
    let r = c.r.clone();
    let color_field = color_row(this, c, "Color", "color", &color, Some(animation::COLOR), window, cx, move |this: &mut Workspace, value: String, cx: &mut Context<Workspace>| {
        let r = r.clone();
        this.editor.update(cx, |editor, cx| editor.set_property(&r, animation::COLOR, AnimValue::Color(value), cx));
    });
    let mut align = div().flex().gap(px(3.));
    for (value, label) in [(TextAlign::Left, "Left"), (TextAlign::Center, "Center"), (TextAlign::Right, "Right")] {
        let r = c.r.clone();
        align = align.child(toggle_button(SharedString::from(format!("align-{label}")), label, text.text_align == value, window).on_click(cx.listener(move |this, _, _, cx| {
            update(this, &r, "Align", cx, move |element| {
                if let ElementKind::Text(text) = &mut element.kind {
                    text.text_align = value;
                }
            })
        })));
    }
    let mut style = div().flex().gap(px(3.));
    type StyleToggle = (&'static str, bool, fn(&mut TextData));
    let toggles: [StyleToggle; 4] = [
        ("B", text.font_weight == FontWeight::Bold, |t| t.font_weight = if t.font_weight == FontWeight::Bold { FontWeight::Normal } else { FontWeight::Bold }),
        ("I", text.font_style == FontStyle::Italic, |t| t.font_style = if t.font_style == FontStyle::Italic { FontStyle::Normal } else { FontStyle::Italic }),
        ("U", text.text_decoration == TextDecoration::Underline, |t| {
            t.text_decoration = if t.text_decoration == TextDecoration::Underline { TextDecoration::None } else { TextDecoration::Underline }
        }),
        ("S", text.text_decoration == TextDecoration::LineThrough, |t| {
            t.text_decoration = if t.text_decoration == TextDecoration::LineThrough { TextDecoration::None } else { TextDecoration::LineThrough }
        }),
    ];
    for (label, active, toggle) in toggles {
        let r = c.r.clone();
        style = style.child(toggle_button(SharedString::from(format!("style-{label}")), label, active, window).w(px(28.)).on_click(cx.listener(move |this, _, _, cx| {
            update(this, &r, "Text style", cx, move |element| {
                if let ElementKind::Text(text) = &mut element.kind {
                    toggle(text);
                }
            })
        })));
    }
    let spacing_key = format!("{}:letter-spacing", c.r.element_id);
    let r = c.r.clone();
    let spacing = this.text_field(&spacing_key, &format_number(text.letter_spacing.unwrap_or(0.0), 0.1), "", window, cx, move |this, value, _, cx| {
        if let Ok(value) = value.trim().parse::<f64>() {
            update(this, &r, "Letter spacing", cx, move |element| {
                if let ElementKind::Text(text) = &mut element.kind {
                    text.letter_spacing = Some(value);
                }
            })
        }
    });
    let height_key = format!("{}:line-height", c.r.element_id);
    let r = c.r.clone();
    let line_height = this.text_field(&height_key, &format_number(text.line_height.unwrap_or(1.2), 0.01), "", window, cx, move |this, value, _, cx| {
        if let Ok(value) = value.trim().parse::<f64>() {
            update(this, &r, "Line height", cx, move |element| {
                if let ElementKind::Text(text) = &mut element.kind {
                    text.line_height = Some(value.clamp(0.1, 10.0));
                }
            })
        }
    });
    let bg_enabled = text.background.enabled;
    let r = c.r.clone();
    let mut background = section("Text background", window).child(row("Box", window).child(toggle_button("bg-enabled", if bg_enabled { "On" } else { "Off" }, bg_enabled, window).on_click(cx.listener(move |this, _, _, cx| {
        update(this, &r, "Text background", cx, move |element| {
            if let ElementKind::Text(text) = &mut element.kind {
                text.background.enabled = !bg_enabled;
            }
        })
    }))));
    if bg_enabled {
        let bg_color = c.color(animation::BACKGROUND_COLOR, &text.background.color);
        let r = c.r.clone();
        background = background.child(color_row(this, c, "Color", "bg-color", &bg_color, Some(animation::BACKGROUND_COLOR), window, cx, move |this: &mut Workspace, value: String, cx: &mut Context<Workspace>| {
            let r = r.clone();
            this.editor.update(cx, |editor, cx| editor.set_property(&r, animation::BACKGROUND_COLOR, AnimValue::Color(value), cx));
        }));
        for (label, path, base) in [
            ("Padding X", "background.paddingX", text.background.padding_x),
            ("Padding Y", "background.paddingY", text.background.padding_y),
            ("Offset X", "background.offsetX", text.background.offset_x),
            ("Offset Y", "background.offsetY", text.background.offset_y),
            ("Radius %", "background.cornerRadius", text.background.corner_radius),
        ] {
            let value = c.number(path, base);
            background = background.child(animated_number(this, c, label, path, value, 1.0, 1.0, window, cx));
        }
    }
    section("Text", window)
        .child(content)
        .child(row("Font", window).child(font_button))
        .child(row("Size", window).child(div().flex_1().child(size)))
        .child(color_field)
        .child(row("Align", window).child(align))
        .child(row("Style", window).child(style))
        .child(row("Spacing", window).child(div().flex_1().child(spacing)))
        .child(row("Line height", window).child(div().flex_1().child(line_height)))
        .child(background)
}

fn graphic_section(this: &mut Workspace, c: &Ctx, window: &mut Window, cx: &mut Context<Workspace>) -> Div {
    let ElementKind::Graphic(graphic) = &c.element.kind else { return div() };
    let Some(definition) = raster::graphics::definition(&graphic.definition_id) else { return div() };
    let mut s = section(format!("{} shape", definition.name), window);
    let mut stroke = section("Stroke", window);
    let mut has_stroke = false;
    for def in &definition.params {
        let r = c.r.clone();
        let key = def.key.clone();
        let animatable = matches!(def.kind, ParamKind::Number { .. });
        let field = param_field(this, c, def, graphic.params.get(&def.key), animatable.then(|| "params.".to_string()), window, cx, move |this, value, cx| {
            let key = key.clone();
            update(this, &r, "Shape", cx, move |element| {
                if let ElementKind::Graphic(graphic) = &mut element.kind {
                    graphic.params.insert(key, value);
                }
            })
        });
        if def.group.as_deref() == Some("stroke") {
            stroke = stroke.child(field);
            has_stroke = true;
        } else {
            s = s.child(field);
        }
    }
    if has_stroke { s.child(stroke) } else { s }
}

fn masks_section(this: &mut Workspace, c: &Ctx, window: &mut Window, cx: &mut Context<Workspace>) -> Div {
    let visual = c.element.visual().expect("visual");
    let mut s = section("Mask", window);
    let Some(mask) = visual.masks.first().cloned() else {
        let r = c.r.clone();
        let quad = super::preview::element_quad(this.editor.read(cx), &c.element);
        return s.child(icons::dropdown_button("add-mask", "Add mask", window).on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
            let (w, h) = quad.map_or((1920.0, 1080.0), |q| (q.w, q.h));
            let entries = MaskType::ALL
                .iter()
                .map(|mask_type| {
                    let (r, mask_type) = (r.clone(), *mask_type);
                    MenuEntry::new(mask_type.label(), false, move |this, _, cx| {
                        let mask = raster::masks::default_mask(mask_type, w, h);
                        update(this, &r, "Add mask", cx, move |element| {
                            if let Some(visual) = element.visual_mut() {
                                visual.masks = vec![mask];
                            }
                        })
                    })
                })
                .collect();
            this.open_menu(event.position(), entries, cx);
        })));
    };
    let r = c.r.clone();
    let inverted = mask.params.inverted;
    s = s.child(
        div()
            .flex()
            .gap(px(4.))
            .child(div().flex_1().text_xs().child(mask.mask_type.label()))
            .child(toggle_button("mask-invert", "Invert", inverted, window).on_click(cx.listener({
                let r = r.clone();
                move |this, _, _, cx| {
                    update(this, &r, "Invert mask", cx, |element| {
                        if let Some(mask) = element.visual_mut().and_then(|v| v.masks.first_mut()) {
                            mask.params.inverted = !mask.params.inverted;
                        }
                    })
                }
            })))
            .child(button("mask-remove", "Remove", window).on_click(cx.listener(move |this, _, _, cx| {
                update(this, &r, "Remove mask", cx, |element| {
                    if let Some(visual) = element.visual_mut() {
                        visual.masks.clear();
                    }
                })
            }))),
    );
    // Mask params live in a typed struct; edit them through JSON so every
    // definition's fields work generically.
    let params_json = serde_json::to_value(&mask.params).unwrap_or_default();
    for def in raster::masks::param_defs(mask.mask_type) {
        if def.key == "inverted" {
            continue;
        }
        let current = params_json.get(&def.key).and_then(|v| match v {
            serde_json::Value::Number(n) => n.as_f64().map(ParamValue::Number),
            serde_json::Value::Bool(b) => Some(ParamValue::Bool(*b)),
            serde_json::Value::String(s) => Some(ParamValue::Text(s.clone())),
            _ => None,
        });
        let r = c.r.clone();
        let key = def.key.clone();
        s = s.child(param_field(this, c, &def, current.as_ref(), None, window, cx, move |this, value, cx| {
            let key = key.clone();
            update(this, &r, "Mask", cx, move |element| {
                let Some(mask) = element.visual_mut().and_then(|v| v.masks.first_mut()) else { return };
                let mut json = serde_json::to_value(&mask.params).unwrap_or_default();
                json[&key] = match value {
                    ParamValue::Number(n) => serde_json::json!(n),
                    ParamValue::Bool(b) => serde_json::json!(b),
                    ParamValue::Text(t) => serde_json::json!(t),
                };
                if let Ok(params) = serde_json::from_value(json) {
                    mask.params = params;
                }
            })
        }));
    }
    s
}

fn effects_section(this: &mut Workspace, c: &Ctx, window: &mut Window, cx: &mut Context<Workspace>) -> Div {
    let visual = c.element.visual().expect("visual");
    let mut s = section("Effects", window);
    for effect in visual.effects.clone() {
        let Some(definition) = params::effect_definition(&effect.effect_type) else { continue };
        let (r_toggle, r_remove, id_toggle, id_remove) = (c.r.clone(), c.r.clone(), effect.id.clone(), effect.id.clone());
        s = s.child(
            div()
                .flex()
                .gap(px(4.))
                .items_center()
                .child(div().flex_1().text_xs().child(definition.name))
                .child(toggle_button(SharedString::from(format!("fx-on-{}", effect.id)), if effect.enabled { "On" } else { "Off" }, effect.enabled, window).on_click(cx.listener(move |this, _, _, cx| {
                    let id = id_toggle.clone();
                    update(this, &r_toggle, "Toggle effect", cx, move |element| {
                        if let Some(effect) = element.visual_mut().and_then(|v| v.effects.iter_mut().find(|e| e.id == id)) {
                            effect.enabled = !effect.enabled;
                        }
                    })
                })))
                .child(icons::icon_button(SharedString::from(format!("fx-remove-{}", effect.id)), Icon::Close, false, window).on_click(cx.listener(move |this, _, _, cx| {
                    let id = id_remove.clone();
                    update(this, &r_remove, "Remove effect", cx, move |element| {
                        if let Some(visual) = element.visual_mut() {
                            visual.effects.retain(|e| e.id != id);
                        }
                        element.animations = element.animations.clone().and_then(|a| {
                            let prefix = format!("effects.{id}.");
                            let paths: Vec<String> = a.bindings.keys().filter(|p| p.starts_with(&prefix)).cloned().collect();
                            paths.iter().try_fold(a, |acc, path| animation::clear_property(Some(&acc), path))
                        });
                    })
                }))),
        );
        for def in &definition.params {
            let prefix = format!("effects.{}.params.", effect.id);
            let (r, id, key) = (c.r.clone(), effect.id.clone(), def.key.clone());
            s = s.child(param_field(this, c, def, effect.params.get(&def.key), Some(prefix), window, cx, move |this, value, cx| {
                let (id, key) = (id.clone(), key.clone());
                update(this, &r, "Effect", cx, move |element| {
                    if let Some(effect) = element.visual_mut().and_then(|v| v.effects.iter_mut().find(|e| e.id == id)) {
                        effect.params.insert(key, value);
                    }
                })
            }));
        }
    }
    s.child(icons::dropdown_button("add-effect", "Add effect", window).on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
        let entries = params::effect_definitions()
            .into_iter()
            .map(|def| {
                let effect_type = def.effect_type;
                MenuEntry::new(def.name, false, move |this, _, cx| add_effect(this, effect_type, cx))
            })
            .collect();
        this.open_menu(event.position(), entries, cx);
    })))
}

fn adjustment_section(this: &mut Workspace, c: &Ctx, window: &mut Window, cx: &mut Context<Workspace>) -> Div {
    let ElementKind::Effect(effect) = &c.element.kind else { return div() };
    let Some(definition) = params::effect_definition(&effect.effect_type) else { return div() };
    let mut s = section(format!("{} adjustment layer", definition.name), window);
    for def in &definition.params {
        let (r, key) = (c.r.clone(), def.key.clone());
        s = s.child(param_field(this, c, def, effect.params.get(&def.key), None, window, cx, move |this, value, cx| {
            let key = key.clone();
            update(this, &r, "Adjustment", cx, move |element| {
                if let ElementKind::Effect(effect) = &mut element.kind {
                    effect.params.insert(key, value);
                }
            })
        }));
    }
    s
}

fn transition_section(this: &mut Workspace, c: &Ctx, window: &mut Window, cx: &mut Context<Workspace>) -> Option<Div> {
    let editor = this.editor.read(cx);
    let track = editor.tracks().track(&c.r.track_id)?.clone();
    let existing = track.transitions.iter().find(|t| t.from_id == c.r.element_id).cloned();
    let has_next = editor::transitions::next_clip(&track, &c.r.element_id).is_some();
    if existing.is_none() && !has_next {
        return None;
    }
    let mut s = section("Transition to next clip", window);
    match existing {
        None => {
            let r = c.r.clone();
            s = s.child(icons::dropdown_button("add-transition", "Add transition", window).on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                let entries = TransitionKind::ALL
                    .iter()
                    .map(|kind| {
                        let (r, kind) = (r.clone(), *kind);
                        MenuEntry::new(kind.label(), false, move |this, _, cx| {
                            this.editor.update(cx, |editor, cx| {
                                let _ = editor.add_transition(&r, kind, editor::transitions::DEFAULT_DURATION_SECONDS, cx);
                            });
                        })
                    })
                    .collect();
                this.open_menu(event.position(), entries, cx);
            })));
        }
        Some(transition) => {
            let (r, kind) = (c.r.clone(), transition.kind);
            let duration = transition.duration.to_seconds_f64();
            s = s.child(row("Kind", window).child(icons::dropdown_button("transition-kind", kind.label(), window).flex_1().on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                let entries = TransitionKind::ALL
                    .iter()
                    .map(|candidate| {
                        let (r, candidate) = (r.clone(), *candidate);
                        MenuEntry::new(candidate.label(), candidate == kind, move |this, _, cx| {
                            this.editor.update(cx, |editor, cx| {
                                let _ = editor.add_transition(&r, candidate, duration, cx);
                            });
                        })
                    })
                    .collect();
                this.open_menu(event.position(), entries, cx);
            }))));
            let r = c.r.clone();
            let field = this.text_field(&format!("{}:transition-duration", c.r.element_id), &format_number(duration, 0.01), "", window, cx, move |this, text, _, cx| {
                if let Ok(seconds) = text.trim().trim_end_matches('s').parse::<f64>() {
                    let r = r.clone();
                    this.editor.update(cx, |editor, cx| {
                        let _ = editor.add_transition(&r, kind, seconds.max(0.04), cx);
                    });
                }
            });
            let id = transition.id.clone();
            s = s
                .child(row("Duration s", window).child(div().flex_1().child(field)))
                .child(button("remove-transition", "Remove transition", window).on_click(cx.listener(move |this, _, _, cx| {
                    let id = id.clone();
                    this.editor.update(cx, |editor, cx| editor.remove_transition(&id, cx));
                })));
        }
    }
    Some(s)
}

fn keyframes_section(c: &Ctx, window: &mut Window, cx: &mut Context<Workspace>) -> Option<Div> {
    let animations = c.element.animations.as_ref()?;
    let mut s = section("Animated properties", window);
    for path in animations.bindings.keys() {
        let count = animation::keyframes_of(Some(animations), path).len();
        let (r, path_owned) = (c.r.clone(), path.clone());
        s = s.child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(div().flex_1().text_xs().child(format!("{path} · {count} key(s)")))
                .child(button(SharedString::from(format!("clear-{path}")), "Clear", window).on_click(cx.listener(move |this, _, _, cx| {
                    let (r, path) = (r.clone(), path_owned.clone());
                    this.editor.update(cx, |editor, cx| editor.clear_animation(&r, &path, cx));
                }))),
        );
    }
    Some(s)
}

pub(super) fn render(this: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) -> AnyElement {
    let colors = window.theme().colors;
    let editor = this.editor.read(cx);
    let selection = editor.primary_selection().map(|(track, element)| Ctx {
        r: ElementRef::new(&track.id, &element.id),
        local: editor.local_time(element),
        element: element.clone(),
        advanced: this.mode.advanced(),
    });
    let advanced = this.mode.advanced();
    let anim_key = SharedString::from(format!("inspector-{}-{:?}", selection.as_ref().map_or("none", |c| c.r.element_id.as_str()), this.mode));
    let count = editor.selection.len();
    let fps = editor.fps();
    let mut body = div().flex().flex_col();
    match selection {
        None => {
            body = body.child(div().p(px(16.)).child(muted_text("Select an element on the timeline or in the preview to edit its properties.", window)));
        }
        Some(c) => {
            let start = super::widgets::timecode(c.element.start_time, fps);
            let duration = format!("{:.2}s", c.element.duration.to_seconds_f64());
            let r = c.r.clone();
            let name_key = format!("{}:name", c.r.element_id);
            let name = this.text_field(&name_key, &c.element.name, "Name", window, cx, move |this, value, _, cx| {
                update(this, &r, "Rename", cx, move |element| element.name = value)
            });
            body = body.child(
                section(format!("{:?}{}", c.element.element_type(), if count > 1 { format!(" (+{} more)", count - 1) } else { String::new() }), window)
                    .child(name)
                    .child(muted_text(format!("Starts {start} · {duration}"), window)),
            );
            if matches!(c.element.kind, ElementKind::Text(_)) {
                body = body.child(text_section(this, &c, window, cx));
            }
            if c.element.visual().is_some() {
                body = body.child(transform_section(this, &c, window, cx));
                if advanced {
                    body = body.child(blending_section(this, &c, window, cx));
                }
            }
            if matches!(c.element.kind, ElementKind::Graphic(_)) {
                body = body.child(graphic_section(this, &c, window, cx));
            }
            if c.element.volume().is_some() {
                body = body.child(audio_section(this, &c, window, cx));
            }
            if c.element.is_retimable() {
                body = body.child(speed_section(this, &c, window, cx));
            }
            if advanced && c.element.is_maskable() {
                body = body.child(masks_section(this, &c, window, cx));
            }
            if advanced && c.element.visual().is_some() {
                body = body.child(effects_section(this, &c, window, cx));
            }
            if matches!(c.element.kind, ElementKind::Effect(_)) {
                body = body.child(adjustment_section(this, &c, window, cx));
            }
            if let Some(transition) = transition_section(this, &c, window, cx) {
                body = body.child(transition);
            }
            if let Some(keys) = keyframes_section(&c, window, cx).filter(|_| advanced) {
                body = body.child(keys);
            }
        }
    }
    div()
        .id("inspector")
        .w(px(320.))
        .flex_none()
        .rounded(px(10.))
        .overflow_hidden()
        .bg(colors.card)
        .overflow_y_scroll()
        .child(div().px(px(12.)).pt(px(12.)).pb(px(4.)).text_xs().font_weight(gpui::FontWeight::SEMIBOLD).text_color(colors.muted_foreground).child("Properties"))
        .child(super::motion::rise_in(body, anim_key, 4.0, super::motion::FAST))
        .into_any_element()
}
