//! The editor header (`components/editor/editor-header.tsx`): project name,
//! file commands, undo/redo and export.

use gpui::{AnyElement, Context, Window, div, prelude::*, px};

use super::widgets::{button, primary_button};
use super::{Dialog, MenuEntry, PathPurpose, Workspace};
use crate::theme::ActiveTheme;

pub(super) fn render(this: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) -> AnyElement {
    let colors = window.theme().colors;
    let editor = this.editor.read(cx);
    let name = editor.project.metadata.name.clone();
    let dirty = editor.dirty;
    let can_undo = editor.history.can_undo();
    let can_redo = editor.history.can_redo();
    let path = editor.project_path.display().to_string();
    let scene_name = editor.project.scene().name.clone();
    let scenes: Vec<(String, String, bool)> = editor.project.scenes.iter().map(|s| (s.id.clone(), s.name.clone(), s.id == editor.project.current_scene_id)).collect();
    let name_input = this.text_field("project-name", &name, "Project name", window, cx, |this, value, _, cx| {
        this.editor.update(cx, |editor, cx| editor.rename_project(&value, cx));
    });
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(40.))
        .px(px(10.))
        .border_b_1()
        .border_color(colors.border)
        .bg(colors.card)
        .child(div().text_sm().font_weight(gpui::FontWeight::BOLD).child("OpenCut"))
        .child(div().w(px(200.)).child(name_input))
        .child(div().text_xs().text_color(colors.muted_foreground).max_w(px(320.)).overflow_hidden().child(if dirty { format!("● {path}") } else { path }))
        .child(div().flex_1())
        .child(button("new-project", "New", window).on_click(cx.listener(|this, _, _, cx| this.new_project(cx))))
        .child(button("scenes", format!("Scene: {scene_name} ▾"), window).on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
            let mut entries: Vec<MenuEntry> = scenes
                .iter()
                .map(|(id, name, current)| {
                    let id = id.clone();
                    MenuEntry::new(name.clone(), *current, move |this, _, cx| this.editor.update(cx, |e, cx| e.switch_scene(&id, cx)))
                })
                .collect();
            entries.push(MenuEntry::new("New scene", false, |this, _, cx| this.editor.update(cx, |e, cx| e.new_scene(cx))));
            entries.push(MenuEntry::new("Rename scene…", false, |this, _, cx| {
                this.dialog = Some(Dialog::ProjectSettings);
                cx.notify();
            }));
            entries.push(MenuEntry::new("Delete scene", false, |this, _, cx| this.editor.update(cx, |e, cx| e.delete_scene(cx))));
            this.open_menu(event.position(), entries, cx);
        })))
        .child(button("recent", "Recent ▾", window).on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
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
                this.open_menu(event.position(), entries, cx);
            }
        })))
        .child(button("open-project", "Open…", window).on_click(cx.listener(|this, _, _, cx| this.ask_for_paths(PathPurpose::Open, cx))))
        .child(button("save-project", "Save", window).on_click(cx.listener(|this, _, _, cx| {
            this.editor.update(cx, |editor, cx| {
                editor.save(cx);
                let path = editor.project_path.display().to_string();
                editor.set_status(format!("Saved {path}"), false, cx);
            })
        })))
        .child(button("save-as", "Save as…", window).on_click(cx.listener(|this, _, _, cx| this.ask_for_paths(PathPurpose::SaveAs, cx))))
        .child(
            button("undo", "↶ Undo", window)
                .when(!can_undo, |b| b.opacity(0.4))
                .on_click(cx.listener(|this, _, _, cx| this.editor.update(cx, |editor, cx| editor.undo(cx)))),
        )
        .child(
            button("redo", "↷ Redo", window)
                .when(!can_redo, |b| b.opacity(0.4))
                .on_click(cx.listener(|this, _, _, cx| this.editor.update(cx, |editor, cx| editor.redo(cx)))),
        )
        .child(button("settings", "Project…", window).on_click(cx.listener(|this, _, _, cx| {
            this.dialog = Some(Dialog::ProjectSettings);
            cx.notify();
        })))
        .child(button("shortcuts", "Shortcuts", window).on_click(cx.listener(|this, _, _, cx| {
            this.dialog = Some(Dialog::Shortcuts);
            cx.notify();
        })))
        .child(primary_button("export", "Export", window).on_click(cx.listener(|this, _, _, cx| {
            this.dialog = Some(Dialog::Export);
            cx.notify();
        })))
        .into_any_element()
}
