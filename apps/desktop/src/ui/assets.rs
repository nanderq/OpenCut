//! The assets panel (`components/editor/panels/assets/`): media library,
//! text, stickers and shapes, effects, captions, adjustment layers and
//! project settings.

use std::sync::Arc;

use gpui::{AnyElement, AppContext, RenderImage, Context, ObjectFit, Render, SharedString, Window, div, img, prelude::*, px, uniform_list};

use super::widgets::{button, muted_text, primary_button, section, toggle_button};
use super::{MenuEntry, PathPurpose, Workspace, motion};
use super::icons::{self, Icon};
use crate::media_library::{LibraryView, SortKey, TypeFilter, ViewMode, format_duration, format_size};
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
    /// The tabs Simple mode shows.
    pub(crate) const SIMPLE: [Tab; 5] = [Tab::Media, Tab::Text, Tab::Stickers, Tab::Transitions, Tab::Captions];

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
    let shown: &[Tab] = if this.mode.advanced() { &Tab::ALL } else { &Tab::SIMPLE };
    let tabs = div().flex().flex_wrap().gap(px(2.)).p(px(6.)).children(shown.iter().map(|tab| {
        let tab = *tab;
        let active = this.assets_tab == tab;
        let pill = div()
            .id(SharedString::from(format!("assets-tab-{}", tab.label())))
            .px(px(9.))
            .h(px(24.))
            .flex()
            .items_center()
            .rounded(px(6.))
            .text_xs()
            .cursor_pointer()
            .when(active, |d| d.text_color(colors.foreground))
            .when(!active, |d| d.text_color(colors.muted_foreground).hover(|s| s.bg(colors.foreground.opacity(0.06)).text_color(colors.foreground)))
            .child(tab.label())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.assets_tab = tab;
                cx.notify();
            }));
        if active {
            // The highlight fades in on the tab just picked.
            let fill = colors.foreground.opacity(0.12);
            gpui::AnimationExt::with_animation(pill, SharedString::from(format!("assets-tab-on-{}", tab.label())), gpui::Animation::new(motion::BASE).with_easing(motion::ease_out), move |pill, t| {
                pill.bg(fill.opacity(fill.a * t))
            })
            .into_any_element()
        } else {
            pill.into_any_element()
        }
    }));
    let tab = this.assets_tab;
    let body = match tab {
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
        .rounded(px(10.))
        .overflow_hidden()
        .bg(colors.card)
        .child(tabs)
        .child(div().mx(px(8.)).h(px(1.)).bg(colors.border))
        .child(motion::rise_in(
            div().id("assets-body").flex_1().min_h(px(0.)).overflow_y_scroll().child(body),
            SharedString::from(format!("assets-body-{}", tab.label())),
            6.0,
            motion::BASE,
        ))
        .into_any_element()
}

fn media(this: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) -> AnyElement {
    let colors = window.theme().colors;
    let view = this.library.clone();
    let search = this.live_text_field("media-search", &view.query, "Search media…", window, cx, |this, value, _, cx| {
        this.library.query = value;
        cx.notify();
    });
    let editor = this.editor.read(cx);
    let (importing, import_total) = (editor.importing, editor.import_total);
    let media = editor.project.media.clone();
    let shown: Vec<(editor::MediaAsset, Option<Arc<RenderImage>>, Option<u64>)> = view
        .apply(&media, &editor.file_sizes)
        .into_iter()
        .map(|i| (media[i].clone(), editor.thumbnails.get(&media[i].id).cloned(), editor.file_sizes.get(&media[i].id).copied()))
        .collect();
    let count_of = |filter: TypeFilter| media.iter().filter(|asset| filter.matches(asset)).count();

    let import_row = div()
        .flex()
        .gap(px(4.))
        .child(icons::primary_icon_label_button("import-media", Icon::Upload, "Import files…", window).flex_1().on_click(cx.listener(|this, _, _, cx| this.ask_for_paths(PathPurpose::Import, cx))))
        .child(icons::icon_label_button("import-folder", Icon::FolderAdd, "Import folder…", false, window).on_click(cx.listener(|this, _, _, cx| this.ask_for_paths(PathPurpose::ImportFolder, cx))));

    let progress = (importing > 0).then(|| {
        let total = import_total.max(importing);
        let done = total - importing;
        div()
            .flex()
            .flex_col()
            .gap(px(3.))
            .child(muted_text(format!("Importing {done} of {total}…"), window))
            .child(div().h(px(3.)).w_full().rounded(px(2.)).bg(colors.muted).child(div().h_full().rounded(px(2.)).bg(colors.primary).w(gpui::relative(done as f32 / total as f32))))
    });

    let controls = (!media.is_empty()).then(|| {
        let view_toggle = div()
            .flex()
            .gap(px(2.))
            .child(icons::icon_button("media-view-list", Icon::List, view.mode == ViewMode::List, window).on_click(cx.listener(|this, _, _, cx| set_view(this, |v| v.mode = ViewMode::List, cx))))
            .child(icons::icon_button("media-view-grid", Icon::Grid, view.mode == ViewMode::Grid, window).on_click(cx.listener(|this, _, _, cx| set_view(this, |v| v.mode = ViewMode::Grid, cx))));
        let filters = div().flex().flex_wrap().gap(px(2.)).children(TypeFilter::ALL.iter().map(|&filter| {
            let count = count_of(filter);
            toggle_button(SharedString::from(format!("media-filter-{filter:?}")), format!("{} {count}", filter.label()), view.filter == filter, window)
                .px(px(6.))
                .when(count == 0 && filter != TypeFilter::All, |b| b.opacity(0.5))
                .on_click(cx.listener(move |this, _, _, cx| set_view(this, |v| v.filter = filter, cx)))
                .into_any_element()
        }));
        let arrow = if view.descending { Icon::ArrowDown } else { Icon::ArrowUp };
        let sort = div()
            .flex()
            .gap(px(2.))
            .child(icons::icon_label_button("media-sort", Icon::Sort, view.sort.label(), false, window).child(icons::icon(Icon::ChevronDown, 12.0, colors.secondary_foreground)).on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                let current = this.library.sort;
                let entries = SortKey::ALL
                    .iter()
                    .map(|&key| MenuEntry::new(key.label(), key == current, move |this, _, cx| set_view(this, |v| v.sort_by(key), cx)))
                    .collect();
                this.open_menu(event.position(), entries, cx);
            })))
            .child(
                icons::icon_button("media-sort-order", arrow, false, window)
                    .on_click(cx.listener(|this, _, _, cx| set_view(this, |v| v.descending = !v.descending, cx))),
            );
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(div().flex().gap(px(4.)).items_center().child(div().flex_1().min_w(px(0.)).child(search)).child(view_toggle))
            .child(filters)
            .child(div().flex().items_center().justify_between().child(muted_text(format!("{} shown", shown.len()), window)).child(sort))
    });

    let items: Vec<AnyElement> = shown.into_iter().map(|(asset, thumb, size)| media_item(&asset, thumb, size, view.mode, window, cx)).collect();
    let body = if media.is_empty() {
        Some(muted_text("Import video, audio, images or GIFs, or a whole folder, or drop files and folders here. Drag an item to the timeline or double-click it.", window))
    } else if items.is_empty() {
        Some(muted_text("No media matches the search or filter.", window))
    } else {
        None
    };
    let list = match view.mode {
        ViewMode::List => div().flex().flex_col().children(items),
        ViewMode::Grid => div().grid().grid_cols(2).gap(px(6.)).children(items),
    };
    div()
        .id("media-library")
        .min_h_full()
        .flex()
        .flex_col()
        .gap(px(6.))
        .p(px(8.))
        .drag_over::<gpui::ExternalPaths>(move |style, _, _, _| style.bg(colors.accent.opacity(0.5)))
        .child(import_row)
        .children(progress)
        .children(controls)
        .children(body)
        .child(list)
        .into_any_element()
}

/// Changes how the library is shown and remembers it for next time.
fn set_view(this: &mut Workspace, change: impl FnOnce(&mut LibraryView), cx: &mut Context<Workspace>) {
    change(&mut this.library);
    this.library.save();
    cx.notify();
}

fn media_item(
    asset: &editor::MediaAsset,
    thumb: Option<Arc<RenderImage>>,
    size: Option<u64>,
    mode: ViewMode,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let colors = window.theme().colors;
    let kind = match asset.media_type {
        editor::MediaType::Video => "Video",
        editor::MediaType::Image if asset.animated => "GIF/anim",
        editor::MediaType::Image => "Image",
        editor::MediaType::Audio => "Audio",
    };
    let duration = asset.duration.map(|d| format_duration(d.to_seconds_f64()));
    let mut detail = vec![kind.to_string()];
    if let (Some(w), Some(h)) = (asset.width, asset.height) {
        detail.push(format!("{w}×{h}"));
    }
    detail.extend(duration.clone());
    detail.extend(size.map(format_size));
    let detail = detail.join(" · ");
    let placeholder = if asset.media_type == editor::MediaType::Audio { Icon::Music } else { Icon::Image };
    let drag = DraggedMedia { media_id: asset.id.clone(), name: asset.name.clone().into() };
    let id = asset.id.clone();
    let path = std::path::PathBuf::from(&asset.path);
    let preview = |w: gpui::Pixels, h: gpui::Pixels| {
        div()
            .w(w)
            .h(h)
            .flex_none()
            .rounded(px(3.))
            .bg(colors.muted)
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center()
            .child(match thumb.clone() {
                Some(image) => img(image).size_full().object_fit(ObjectFit::Cover).into_any_element(),
                None => icons::icon(placeholder, 18.0, colors.muted_foreground).into_any_element(),
            })
    };
    let add_id = id.clone();
    let add = icons::icon_button(SharedString::from(format!("add-{id}")), Icon::Plus, false, window).w(px(22.)).h(px(22.)).on_click(cx.listener(move |this, _, _, cx| {
        let id = add_id.clone();
        this.editor.update(cx, |editor, cx| editor.add_media_to_timeline(&id, cx));
        cx.stop_propagation();
    }));
    let remove_id = id.clone();
    let remove = icons::icon_button(SharedString::from(format!("remove-{id}")), Icon::Close, false, window).w(px(22.)).h(px(22.)).on_click(cx.listener(move |this, _, _, cx| {
        let id = remove_id.clone();
        this.editor.update(cx, |editor, cx| editor.remove_media(&id, cx));
        cx.stop_propagation();
    }));
    let (click_id, menu_id) = (id.clone(), id.clone());
    let item = div()
        .id(SharedString::from(format!("media-{id}")))
        .group("media-item")
        .rounded(px(4.))
        .hover(|s| s.bg(colors.accent))
        .cursor_grab()
        .on_drag(drag, |drag, _, _, cx| cx.new(|_| drag.clone()))
        .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
            if event.click_count() >= 2 {
                this.editor.update(cx, |editor, cx| editor.add_media_to_timeline(&click_id, cx));
            }
        }))
        .on_mouse_down(
            gpui::MouseButton::Right,
            cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                let (add, remove) = (menu_id.clone(), menu_id.clone());
                let path = path.clone();
                let entries = vec![
                    MenuEntry::new("Add to timeline at playhead", false, move |this, _, cx| this.editor.update(cx, |e, cx| e.add_media_to_timeline(&add, cx))),
                    MenuEntry::new(REVEAL_LABEL, false, move |_, _, cx| cx.reveal_path(&path)),
                    MenuEntry::new("Remove from library", false, move |this, _, cx| this.editor.update(cx, |e, cx| e.remove_media(&remove, cx))),
                ];
                this.open_menu(event.position, entries, cx);
                cx.stop_propagation();
            }),
        );
    match mode {
        ViewMode::List => item
            .flex()
            .items_center()
            .gap(px(8.))
            .p(px(4.))
            .child(preview(px(64.), px(40.)))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .child(div().text_xs().overflow_hidden().whitespace_nowrap().text_ellipsis().child(asset.name.clone()))
                    .child(div().text_size(px(10.)).overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(colors.muted_foreground).child(detail)),
            )
            .child(add)
            .child(remove)
            .into_any_element(),
        ViewMode::Grid => item
            .relative()
            .flex()
            .flex_col()
            .gap(px(3.))
            .p(px(3.))
            .child(
                preview(px(132.), px(74.)).relative().children(duration.map(|d| {
                    div().absolute().bottom(px(3.)).right(px(3.)).px(px(4.)).rounded(px(3.)).bg(gpui::black().opacity(0.6)).text_color(gpui::white()).text_size(px(10.)).child(d)
                })),
            )
            .child(div().text_xs().overflow_hidden().whitespace_nowrap().text_ellipsis().child(asset.name.clone()))
            .child(
                div()
                    .absolute()
                    .top(px(6.))
                    .right(px(6.))
                    .flex()
                    .gap(px(2.))
                    .opacity(0.)
                    .group_hover("media-item", |s| s.opacity(1.))
                    .child(add)
                    .child(remove),
            )
            .into_any_element(),
    }
}

const REVEAL_LABEL: &str = if cfg!(target_os = "macos") {
    "Show in Finder"
} else if cfg!(target_os = "windows") {
    "Show in Explorer"
} else {
    "Show in file manager"
};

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
