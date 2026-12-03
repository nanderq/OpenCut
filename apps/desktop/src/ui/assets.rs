//! The assets panel (`components/editor/panels/assets/`): media library,
//! text, stickers and shapes, effects, captions, adjustment layers and
//! project settings.

use gpui::{AnyElement, AppContext, Context, ObjectFit, Render, SharedString, Window, div, img, prelude::*, px, uniform_list};

use super::widgets::{button, muted_text, primary_button, section};
use super::{PathPurpose, Workspace};
use crate::theme::ActiveTheme;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Tab {
    Media,
    Text,
    Stickers,
    Effects,
    Transitions,
    Captions,
    Adjustment,
    Settings,
}

impl Tab {
    const ALL: [Tab; 8] = [Tab::Media, Tab::Text, Tab::Stickers, Tab::Effects, Tab::Transitions, Tab::Captions, Tab::Adjustment, Tab::Settings];

    fn label(self) -> &'static str {
        match self {
            Tab::Media => "Media",
            Tab::Text => "Text",
            Tab::Stickers => "Stickers",
            Tab::Effects => "Effects",
            Tab::Transitions => "Transitions",
            Tab::Captions => "Captions",
            Tab::Adjustment => "Adjust",
            Tab::Settings => "Settings",
        }
    }
}

/// Media dragged from the library onto the timeline.
#[derive(Clone)]
pub(crate) struct DraggedMedia {
    pub media_id: String,
    pub name: SharedString,
}

impl Render for DraggedMedia {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let colors = window.theme().colors;
        div().px(px(8.)).py(px(4.)).rounded(px(4.)).bg(colors.primary).text_color(colors.primary_foreground).text_xs().child(self.name.clone())
    }
}

pub(super) fn render(this: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) -> AnyElement {
    let colors = window.theme().colors;
    let tabs = div().flex().flex_wrap().gap(px(2.)).p(px(6.)).border_b_1().border_color(colors.border).children(Tab::ALL.iter().map(|tab| {
        let tab = *tab;
        let active = this.assets_tab == tab;
        div()
            .id(SharedString::from(format!("assets-tab-{}", tab.label())))
            .px(px(8.))
            .py(px(3.))
            .rounded(px(4.))
            .text_xs()
            .cursor_pointer()
            .when(active, |d| d.bg(colors.accent).text_color(colors.accent_foreground))
            .when(!active, |d| d.text_color(colors.muted_foreground).hover(|s| s.bg(colors.accent)))
            .child(tab.label())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.assets_tab = tab;
                cx.notify();
            }))
    }));
    let body = match this.assets_tab {
        Tab::Media => media(this, window, cx),
        Tab::Text => text(window, cx),
        Tab::Stickers => stickers(this, window, cx),
        Tab::Effects => effects(this, window, cx),
        Tab::Transitions => transitions(this, window, cx),
        Tab::Captions => captions(window, cx),
        Tab::Adjustment => adjustment(window, cx),
        Tab::Settings => super::dialogs::project_settings(this, window, cx),
    };
    div()
        .id("assets-panel")
        .w(px(300.))
        .flex_none()
        .flex()
        .flex_col()
        .border_r_1()
        .border_color(colors.border)
        .bg(colors.sidebar)
        .child(tabs)
        .child(div().id("assets-body").flex_1().min_h(px(0.)).overflow_y_scroll().child(body))
        .into_any_element()
}

fn media(this: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) -> AnyElement {
    let colors = window.theme().colors;
    let editor = this.editor.read(cx);
    let importing = editor.importing;
    let items: Vec<AnyElement> = editor
        .project
        .media
        .iter()
        .map(|asset| {
            let id = asset.id.clone();
            let thumb = editor.thumbnails.get(&asset.id).cloned();
            let kind = match asset.media_type {
                editor::MediaType::Video => "Video",
                editor::MediaType::Image if asset.animated => "GIF/anim",
                editor::MediaType::Image => "Image",
                editor::MediaType::Audio => "Audio",
            };
            let detail = match (asset.duration, asset.width, asset.height) {
                (Some(d), Some(w), Some(h)) => format!("{kind} · {w}×{h} · {:.1}s", d.to_seconds_f64()),
                (None, Some(w), Some(h)) => format!("{kind} · {w}×{h}"),
                (Some(d), _, _) => format!("{kind} · {:.1}s", d.to_seconds_f64()),
                _ => kind.to_string(),
            };
            let drag = DraggedMedia { media_id: asset.id.clone(), name: asset.name.clone().into() };
            let add_id = id.clone();
            let remove_id = id.clone();
            div()
                .id(SharedString::from(format!("media-{}", asset.id)))
                .flex()
                .items_center()
                .gap(px(8.))
                .p(px(4.))
                .rounded(px(4.))
                .hover(|s| s.bg(colors.accent))
                .cursor_grab()
                .on_drag(drag, |drag, _, _, cx| cx.new(|_| drag.clone()))
                .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                    if event.click_count() >= 2 {
                        this.editor.update(cx, |editor, cx| editor.add_media_to_timeline(&add_id, cx));
                    }
                }))
                .child(
                    div()
                        .w(px(64.))
                        .h(px(40.))
                        .flex_none()
                        .rounded(px(3.))
                        .bg(colors.muted)
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(match thumb {
                            Some(image) => img(image).size_full().object_fit(ObjectFit::Cover).into_any_element(),
                            None => div().text_xs().text_color(colors.muted_foreground).child(if kind == "Audio" { "♪" } else { "…" }).into_any_element(),
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .child(div().text_xs().overflow_hidden().whitespace_nowrap().child(asset.name.clone()))
                        .child(div().text_size(px(10.)).text_color(colors.muted_foreground).child(detail)),
                )
                .child(button(SharedString::from(format!("add-{id}")), "+", window).w(px(24.)).px(px(0.)).on_click(cx.listener(move |this, _, _, cx| {
                    let id = id.clone();
                    this.editor.update(cx, |editor, cx| editor.add_media_to_timeline(&id, cx));
                    cx.stop_propagation();
                })))
                .child(button(SharedString::from(format!("remove-{remove_id}")), "✕", window).w(px(24.)).px(px(0.)).on_click(cx.listener(move |this, _, _, cx| {
                    let id = remove_id.clone();
                    this.editor.update(cx, |editor, cx| editor.remove_media(&id, cx));
                    cx.stop_propagation();
                })))
                .into_any_element()
        })
        .collect();
    let empty = items.is_empty();
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .p(px(8.))
        .child(primary_button("import-media", "Import media…", window).on_click(cx.listener(|this, _, _, cx| this.ask_for_paths(PathPurpose::Import, cx))))
        .when(importing > 0, |d| d.child(muted_text(format!("Importing {importing} file(s)…"), window)))
        .when(empty, |d| d.child(muted_text("Import video, audio, images or GIFs, or drop files on the window. Drag an item to the timeline or click +.", window)))
        .children(items)
        .into_any_element()
}

fn text(window: &mut Window, cx: &mut Context<Workspace>) -> AnyElement {
    section("Text", window)
        .child(primary_button("add-text", "Add text at playhead", window).on_click(cx.listener(|this, _, _, cx| this.editor.update(cx, |editor, cx| editor.add_text(cx)))))
        .child(muted_text("Edit the text, font and colours in the properties panel.", window))
        .into_any_element()
}

fn stickers(this: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) -> AnyElement {
    let colors = window.theme().colors;
    let shapes: Vec<AnyElement> = raster::graphics::definitions()
        .into_iter()
        .map(|definition| {
            let id = definition.id;
            button(SharedString::from(format!("graphic-{id}")), definition.name, window)
                .on_click(cx.listener(move |this, _, _, cx| this.editor.update(cx, |editor, cx| editor.add_graphic(id, cx))))
                .into_any_element()
        })
        .collect();
    let filter = this.sticker_filter.to_lowercase();
    let search = this.text_field("sticker-search", &this.sticker_filter.clone(), "Search flags…", window, cx, |this, value, _, cx| {
        this.sticker_filter = value;
        cx.notify();
    });
    let catalog: Vec<raster::stickers::StickerInfo> = raster::stickers::catalog()
        .into_iter()
        .filter(|sticker| filter.is_empty() || sticker.name.to_lowercase().contains(&filter) || sticker.id.to_lowercase().contains(&filter))
        .collect();
    let count = catalog.len();
    let list = uniform_list(
        "sticker-list",
        count,
        cx.processor(move |_this, range: std::ops::Range<usize>, _window, cx| {
            range
                .map(|index| {
                    let sticker = &catalog[index];
                    let id = sticker.id.clone();
                    div()
                        .id(SharedString::from(format!("sticker-{}", sticker.id)))
                        .h(px(24.))
                        .px(px(6.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_xs()
                        .rounded(px(3.))
                        .cursor_pointer()
                        .hover(|s| s.bg(colors.accent))
                        .child(sticker.name.clone())
                        .child(div().text_size(px(10.)).text_color(colors.muted_foreground).child(sticker.category.clone()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let id = id.clone();
                            this.editor.update(cx, |editor, cx| editor.add_sticker(&id, cx));
                        }))
                })
                .collect::<Vec<_>>()
        }),
    )
    .h(px(360.));
    div()
        .flex()
        .flex_col()
        .child(section("Shapes", window).child(div().flex().flex_wrap().gap(px(4.)).children(shapes)))
        .child(section("Stickers", window).child(search).child(list))
        .into_any_element()
}

fn effects(this: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) -> AnyElement {
    let has_visual = this.editor.read(cx).primary_selection().is_some_and(|(_, e)| e.visual().is_some());
    let mut body = section("Effects", window);
    for definition in editor::params::effect_definitions() {
        let effect_type = definition.effect_type;
        body = body.child(
            div()
                .flex()
                .gap(px(4.))
                .child(
                    button(SharedString::from(format!("apply-{effect_type}")), format!("Apply {} to selection", definition.name), window)
                        .when(!has_visual, |b| b.opacity(0.4))
                        .on_click(cx.listener(move |this, _, _, cx| super::inspector::add_effect(this, effect_type, cx))),
                )
                .child(
                    button(SharedString::from(format!("layer-{effect_type}")), "As layer", window)
                        .on_click(cx.listener(move |this, _, _, cx| this.editor.update(cx, |editor, cx| editor.add_adjustment_layer(effect_type, cx)))),
                ),
        );
    }
    body.child(muted_text("Effects on an element affect only it; an adjustment layer affects everything below it.", window)).into_any_element()
}

fn transitions(this: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) -> AnyElement {
    let selected = this.editor.read(cx).selection.last().cloned();
    let mut body = section("Transitions", window);
    for kind in editor::TransitionKind::ALL {
        let r = selected.clone();
        body = body.child(
            button(SharedString::from(format!("transition-{kind:?}")), kind.label(), window)
                .when(r.is_none(), |b| b.opacity(0.4))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(r) = r.clone() {
                        this.editor.update(cx, |editor, cx| {
                            let _ = editor.add_transition(&r, kind, editor::transitions::DEFAULT_DURATION_SECONDS, cx);
                        });
                    }
                })),
        );
    }
    body.child(muted_text("Select a clip, then pick a transition into the clip right after it on the same track. Edit or remove it in the properties panel.", window)).into_any_element()
}

fn captions(window: &mut Window, cx: &mut Context<Workspace>) -> AnyElement {
    section("Captions", window)
        .child(primary_button("import-subtitles", "Import .srt / .ass…", window).on_click(cx.listener(|this, _, _, cx| this.ask_for_paths(PathPurpose::Subtitles, cx))))
        .child(muted_text("Each cue becomes a text element on a new track. Styles from .ass files are kept.", window))
        .into_any_element()
}

fn adjustment(window: &mut Window, cx: &mut Context<Workspace>) -> AnyElement {
    let mut body = section("Adjustment layers", window);
    for definition in editor::params::effect_definitions() {
        let effect_type = definition.effect_type;
        body = body.child(
            button(SharedString::from(format!("adjust-{effect_type}")), format!("{} layer", definition.name), window)
                .on_click(cx.listener(move |this, _, _, cx| this.editor.update(cx, |editor, cx| editor.add_adjustment_layer(effect_type, cx)))),
        );
    }
    body.into_any_element()
}
