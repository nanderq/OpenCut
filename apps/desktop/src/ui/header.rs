//! The editor header (`components/editor/editor-header.tsx`): project name,
//! a File menu, the Simple/Advanced switch, undo/redo and export.

use gpui::{AnyElement, Context, Point, Pixels, SharedString, Window, div, prelude::*, px};

use super::icons::{self, Icon};
use super::motion;
use super::widgets::primary_button;
use super::{Dialog, EditMode, MenuEntry, PathPurpose, Workspace};
use crate::theme::ActiveTheme;

/// `⌘S` on macOS, `Ctrl+S` elsewhere.
pub(crate) fn shortcut(key: &str) -> SharedString {
    if cfg!(target_os = "macos") { format!("⌘{key}").into() } else { format!("Ctrl+{key}").into() }
}

fn file_menu(this: &mut Workspace, position: Point<Pixels>, cx: &mut Context<Workspace>) {
    let entries = vec![
        MenuEntry::new("New project", false, |this, _, cx| this.new_project(cx)).hint(shortcut("N")),
        MenuEntry::new("Open…", false, |this, _, cx| this.ask_for_paths(PathPurpose::Open, cx)).hint(shortcut("O")),
        MenuEntry::new("Open recent…", false, move |this, _, cx| recent_menu(this, position, cx)),
        MenuEntry::separator(),
        MenuEntry::new("Save", false, |this, _, cx| {
            this.editor.update(cx, |editor, cx| {
                editor.save(cx);
                let path = editor.project_path.display().to_string();
                editor.set_status(format!("Saved {path}"), false, cx);
            })
        })
        .hint(shortcut("S")),
        MenuEntry::new("Save as…", false, |this, _, cx| this.ask_for_paths(PathPurpose::SaveAs, cx)).hint(shortcut("⇧S")),
        MenuEntry::separator(),
        MenuEntry::new("Import media…", false, |this, _, cx| this.ask_for_paths(PathPurpose::Import, cx)).hint(shortcut("I")),
        MenuEntry::new("Project settings…", false, |this, _, cx| {
            this.dialog = Some(Dialog::ProjectSettings);
            cx.notify();
        }),
        MenuEntry::new("Keyboard shortcuts", false, |this, _, cx| {
            this.dialog = Some(Dialog::Shortcuts);
            cx.notify();
        }),
    ];
    this.open_menu(position, entries, cx);
}

fn recent_menu(this: &mut Workspace, position: Point<Pixels>, cx: &mut Context<Workspace>) {
    let entries: Vec<MenuEntry> = crate::storage::recent_projects()
        .into_iter()
        .take(12)
        .map(|recent| {
            let path = recent.path.clone();
            MenuEntry::new(format!("{} — {}", recent.name, recent.path.display()), false, move |this, _, cx| this.open_project(path.clone(), cx))
        })
        .collect();
    if entries.is_empty() {
        this.editor.update(cx, |e, cx| e.set_status("No recent projects yet", false, cx));
    } else {
        // A new position so the menu replays its entrance.
        this.open_menu(position + gpui::point(px(0.), px(1.)), entries, cx);
    }
}

const SEGMENT: f32 = 78.0;

/// The Simple | Advanced switch; its thumb slides to the chosen side.
fn mode_switch(this: &Workspace, window: &Window, cx: &mut Context<Workspace>) -> AnyElement {
    let colors = window.theme().colors;
    let mode = this.mode;
    let offset = |m: EditMode| if m.advanced() { SEGMENT } else { 0.0 };
    let (from, to) = (offset(if mode.advanced() { EditMode::Simple } else { EditMode::Advanced }), offset(mode));
    let thumb = gpui::AnimationExt::with_animation(
        div().absolute().top(px(2.)).h(px(22.)).w(px(SEGMENT)).rounded(px(6.)).bg(colors.foreground.opacity(0.14)),
        SharedString::from(format!("mode-thumb-{mode:?}")),
        gpui::Animation::new(motion::BASE).with_easing(motion::ease_out),
        move |thumb, t| thumb.left(px(2.0 + motion::lerp(from, to, t))),
    );
    let segment = |m: EditMode, label: &'static str| {
        let active = m == mode;
        div()
            .id(SharedString::from(format!("mode-{label}")))
            .relative()
            .w(px(SEGMENT))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .cursor_pointer()
            .text_color(if active { colors.foreground } else { colors.muted_foreground })
            .when(!active, |d| d.hover(|s| s.text_color(colors.foreground)))
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| this.set_mode(m, cx)))
    };
    div()
        .relative()
        .flex()
        .h(px(26.))
        .p(px(2.))
        .rounded(px(8.))
        .bg(colors.foreground.opacity(0.06))
        .child(thumb)
        .child(segment(EditMode::Simple, "Simple"))
        .child(segment(EditMode::Advanced, "Advanced"))
        .into_any_element()
}

pub(super) fn render(this: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) -> AnyElement {
    let colors = window.theme().colors;
    let editor = this.editor.read(cx);
    let name = editor.project.metadata.name.clone();
    let dirty = editor.dirty;
    let can_undo = editor.history.can_undo();
    let can_redo = editor.history.can_redo();
    let scene_name = editor.project.scene().name.clone();
    let scene_count = editor.project.scenes.len();
    let scenes: Vec<(String, String, bool)> = editor.project.scenes.iter().map(|s| (s.id.clone(), s.name.clone(), s.id == editor.project.current_scene_id)).collect();
    let advanced = this.mode.advanced();
    let name_input = this.text_field("project-name", &name, "Project name", window, cx, |this, value, _, cx| {
        this.editor.update(cx, |editor, cx| editor.rename_project(&value, cx));
    });
    let switch = mode_switch(this, window, cx);

    let left = div()
        .flex()
        .flex_1()
        .items_center()
        .gap(px(8.))
        .child(div().text_sm().font_weight(gpui::FontWeight::BOLD).pr(px(4.)).child("OpenCut"))
        .child(icons::dropdown_button("file-menu", "File", window).w(px(64.)).on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| file_menu(this, event.position(), cx))))
        .child(div().w(px(200.)).child(name_input))
        // Unsaved changes: a dot that fades in.
        .when(dirty, |d| d.child(motion::fade_in(div().size(px(6.)).flex_none().rounded_full().bg(colors.chart_4), "dirty-dot", motion::BASE)));

    // Scenes are an advanced feature, unless the project already has some.
    let show_scenes = advanced || scene_count > 1;
    let right = div()
        .flex()
        .flex_1()
        .items_center()
        .justify_end()
        .gap(px(4.))
        .when(show_scenes, |d| {
            d.child(icons::dropdown_button("scenes", format!("Scene: {scene_name}"), window).px(px(10.)).on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                let mut entries: Vec<MenuEntry> = scenes
                    .iter()
                    .map(|(id, name, current)| {
                        let id = id.clone();
                        MenuEntry::new(name.clone(), *current, move |this, _, cx| this.editor.update(cx, |e, cx| e.switch_scene(&id, cx)))
                    })
                    .collect();
                entries.push(MenuEntry::separator());
                entries.push(MenuEntry::new("New scene", false, |this, _, cx| this.editor.update(cx, |e, cx| e.new_scene(cx))));
                entries.push(MenuEntry::new("Rename scene…", false, |this, _, cx| {
                    this.dialog = Some(Dialog::ProjectSettings);
                    cx.notify();
                }));
                entries.push(MenuEntry::new("Delete scene", false, |this, _, cx| this.editor.update(cx, |e, cx| e.delete_scene(cx))));
                this.open_menu(event.position(), entries, cx);
            })))
            .child(div().w(px(6.)))
        })
        .child(
            icons::tool_button("undo", Icon::Undo, format!("Undo ({})", shortcut("Z")), false, window)
                .when(!can_undo, |b| b.opacity(0.35))
                .on_click(cx.listener(|this, _, _, cx| this.editor.update(cx, |editor, cx| editor.undo(cx)))),
        )
        .child(
            icons::tool_button("redo", Icon::Redo, format!("Redo ({})", shortcut("⇧Z")), false, window)
                .when(!can_redo, |b| b.opacity(0.35))
                .on_click(cx.listener(|this, _, _, cx| this.editor.update(cx, |editor, cx| editor.redo(cx)))),
        )
        .child(div().w(px(6.)))
        .child(primary_button("export", "Export", window).h(px(28.)).px(px(14.)).font_weight(gpui::FontWeight::MEDIUM).on_click(cx.listener(|this, _, _, cx| {
            this.dialog = Some(Dialog::Export);
            cx.notify();
        })));

    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .h(px(44.))
        .w_full()
        .px(px(12.))
        .bg(colors.background)
        .child(left)
        .child(switch)
        .child(right)
        .into_any_element()
}
