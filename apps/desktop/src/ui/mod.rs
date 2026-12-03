//! The editor window (`components/editor/`): header, assets, preview,
//! properties and timeline, plus key bindings, popups and dialogs.

mod assets;
mod dialogs;
mod header;
mod inspector;
mod mcp_tools;
mod preview;
mod timeline;
pub(crate) mod widgets;

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use editor::timeline::RetainSide;
use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, Focusable, KeyBinding, MouseButton, MouseMoveEvent, MouseUpEvent,
    Pixels, Point, SharedString, Subscription, Window, actions, anchored, deferred, div, prelude::*, px,
};

use crate::components::text_input::{self, TextInput, TextInputEvent};
use crate::state::Editor;
use crate::theme::ActiveTheme;

actions!(
    opencut,
    [
        TogglePlay,
        SeekForward,
        SeekBackward,
        FrameStepForward,
        FrameStepBackward,
        JumpForward,
        JumpBackward,
        GotoStart,
        GotoEnd,
        Split,
        SplitLeft,
        SplitRight,
        DeleteSelected,
        CopySelected,
        PasteCopied,
        ToggleSnapping,
        ToggleRipple,
        SelectAll,
        CancelInteraction,
        DuplicateSelected,
        Undo,
        Redo,
        ToggleBookmark,
        ToggleMutedSelected,
        ToggleHiddenSelected,
        ToggleSourceAudio,
        Save,
        SaveAs,
        OpenProject,
        NewProject,
        ImportMedia,
        ExportProject,
        ZoomIn,
        ZoomOut,
        Quit,
    ]
);

pub(crate) const EDITOR_CONTEXT: &str = "Editor";

/// Default shortcuts from `actions/definitions.ts`, plus file commands.
pub(crate) fn bind_keys(cx: &mut App) {
    text_input::bind_keys(cx);
    // Single keys and clipboard keys must not fire while typing.
    let keys = Some("Editor && !TextInput");
    let any = Some(EDITOR_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("space", TogglePlay, keys),
        KeyBinding::new("k", TogglePlay, keys),
        KeyBinding::new("l", SeekForward, keys),
        KeyBinding::new("j", SeekBackward, keys),
        KeyBinding::new("right", FrameStepForward, keys),
        KeyBinding::new("left", FrameStepBackward, keys),
        KeyBinding::new("shift-right", JumpForward, keys),
        KeyBinding::new("shift-left", JumpBackward, keys),
        KeyBinding::new("home", GotoStart, keys),
        KeyBinding::new("enter", GotoStart, keys),
        KeyBinding::new("end", GotoEnd, keys),
        KeyBinding::new("s", Split, keys),
        KeyBinding::new("q", SplitLeft, keys),
        KeyBinding::new("w", SplitRight, keys),
        KeyBinding::new("backspace", DeleteSelected, keys),
        KeyBinding::new("delete", DeleteSelected, keys),
        KeyBinding::new("ctrl-c", CopySelected, keys),
        KeyBinding::new("cmd-c", CopySelected, keys),
        KeyBinding::new("ctrl-v", PasteCopied, keys),
        KeyBinding::new("cmd-v", PasteCopied, keys),
        KeyBinding::new("n", ToggleSnapping, keys),
        KeyBinding::new("ctrl-a", SelectAll, keys),
        KeyBinding::new("cmd-a", SelectAll, keys),
        KeyBinding::new("escape", CancelInteraction, keys),
        KeyBinding::new("ctrl-d", DuplicateSelected, keys),
        KeyBinding::new("cmd-d", DuplicateSelected, keys),
        KeyBinding::new("ctrl-z", Undo, keys),
        KeyBinding::new("cmd-z", Undo, keys),
        KeyBinding::new("ctrl-shift-z", Redo, keys),
        KeyBinding::new("cmd-shift-z", Redo, keys),
        KeyBinding::new("ctrl-y", Redo, keys),
        KeyBinding::new("b", ToggleBookmark, keys),
        KeyBinding::new("ctrl-s", Save, any),
        KeyBinding::new("cmd-s", Save, any),
        KeyBinding::new("ctrl-shift-s", SaveAs, any),
        KeyBinding::new("cmd-shift-s", SaveAs, any),
        KeyBinding::new("ctrl-o", OpenProject, any),
        KeyBinding::new("cmd-o", OpenProject, any),
        KeyBinding::new("ctrl-n", NewProject, any),
        KeyBinding::new("cmd-n", NewProject, any),
        KeyBinding::new("ctrl-i", ImportMedia, any),
        KeyBinding::new("cmd-i", ImportMedia, any),
        KeyBinding::new("ctrl-e", ExportProject, any),
        KeyBinding::new("cmd-e", ExportProject, any),
        KeyBinding::new("ctrl-=", ZoomIn, keys),
        KeyBinding::new("ctrl--", ZoomOut, keys),
        KeyBinding::new("ctrl-q", Quit, any),
        KeyBinding::new("cmd-q", Quit, any),
    ]);
}

type MenuAction = Rc<dyn Fn(&mut Workspace, &mut Window, &mut Context<Workspace>)>;

/// One entry of a popup menu.
pub(crate) struct MenuEntry {
    pub label: SharedString,
    pub checked: bool,
    pub action: MenuAction,
}

impl MenuEntry {
    pub(crate) fn new(label: impl Into<SharedString>, checked: bool, action: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static) -> Self {
        Self { label: label.into(), checked, action: Rc::new(action) }
    }
}

type SubmitHandler = Rc<dyn Fn(&mut Workspace, String, &mut Window, &mut Context<Workspace>)>;

pub(crate) enum Dialog {
    Export,
    /// Asks for a path when there's no system file picker.
    Path { title: SharedString, purpose: PathPurpose },
    ProjectSettings,
    Shortcuts,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum PathPurpose {
    Import,
    Open,
    SaveAs,
    ExportTo,
    Subtitles,
}

pub(crate) struct Workspace {
    pub editor: Entity<Editor>,
    focus_handle: FocusHandle,
    inputs: HashMap<String, Entity<TextInput>>,
    input_handlers: HashMap<String, SubmitHandler>,
    _subscriptions: Vec<Subscription>,
    pub menu: Option<(Point<Pixels>, Vec<MenuEntry>)>,
    pub dialog: Option<Dialog>,
    pub assets_tab: assets::Tab,
    pub sticker_filter: String,
    pub timeline: timeline::TimelineState,
    pub preview: preview::PreviewState,
    pub uniform_scale: bool,
    pub mcp_calls: async_channel::Sender<crate::mcp::ToolCall>,
    pub mcp_message: Option<(String, bool)>,
}

impl Workspace {
    pub(crate) fn new(editor: Entity<Editor>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle);
        let subscriptions = vec![cx.observe(&editor, |_, _, cx| cx.notify())];
        // Claude Code's tool calls run here, on the UI thread.
        let (mcp_calls, receiver) = async_channel::unbounded::<crate::mcp::ToolCall>();
        cx.spawn(async move |this, cx| {
            while let Ok(call) = receiver.recv().await {
                if this.update(cx, |this, cx| mcp_tools::handle(this, call, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let settings = crate::mcp::McpSettings::load();
        let mut mcp_message = None;
        if settings.enabled
            && let Err(error) = crate::mcp::start(&settings, mcp_calls.clone())
        {
            mcp_message = Some((format!("Claude Code connection unavailable: {error}"), true));
        }
        Self {
            editor,
            focus_handle,
            inputs: HashMap::new(),
            input_handlers: HashMap::new(),
            _subscriptions: subscriptions,
            menu: None,
            dialog: None,
            assets_tab: assets::Tab::Media,
            sticker_filter: String::new(),
            timeline: timeline::TimelineState::default(),
            preview: preview::PreviewState::default(),
            uniform_scale: true,
            mcp_calls,
            mcp_message,
        }
    }

    /// Replaces the open project.
    pub(crate) fn set_editor(&mut self, editor: Entity<Editor>, cx: &mut Context<Self>) {
        self.editor.update(cx, |old, cx| {
            if old.dirty {
                old.save(cx);
            }
            old.pause(cx);
        });
        self._subscriptions = vec![cx.observe(&editor, |_, _, cx| cx.notify())];
        self.editor = editor;
        self.inputs.clear();
        self.input_handlers.clear();
        self.timeline = timeline::TimelineState::default();
        cx.notify();
    }

    /// A text field that keeps its state across renders. `value` refreshes
    /// it while it isn't being edited; `on_submit` runs on Enter or blur.
    pub(crate) fn text_field(
        &mut self,
        key: &str,
        value: &str,
        placeholder: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
        on_submit: impl Fn(&mut Workspace, String, &mut Window, &mut Context<Workspace>) + 'static,
    ) -> Entity<TextInput> {
        let input = match self.inputs.get(key) {
            Some(input) => input.clone(),
            None => {
                let input = cx.new(|cx| TextInput::new(cx, value.to_string(), placeholder.to_string()));
                let key_owned = key.to_string();
                let subscription = cx.subscribe_in(&input, window, move |this, _, event: &TextInputEvent, window, cx| {
                    if let TextInputEvent::Submit(text) = event
                        && let Some(handler) = this.input_handlers.get(&key_owned).cloned()
                    {
                        handler(this, text.clone(), window, cx);
                    }
                });
                self._subscriptions.push(subscription);
                self.inputs.insert(key.to_string(), input.clone());
                input
            }
        };
        input.update(cx, |input, cx| input.set_text(value.to_string(), window, cx));
        self.input_handlers.insert(key.to_string(), Rc::new(on_submit));
        input
    }

    pub(crate) fn open_menu(&mut self, position: Point<Pixels>, entries: Vec<MenuEntry>, cx: &mut Context<Self>) {
        self.menu = Some((position, entries));
        cx.notify();
    }

    fn render_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (position, entries) = self.menu.as_ref()?;
        let colors = window.theme().colors;
        let items: Vec<AnyElement> = entries
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                let action = entry.action.clone();
                div()
                    .id(("menu-item", index))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(8.))
                    .py(px(4.))
                    .rounded(px(4.))
                    .text_xs()
                    .cursor_pointer()
                    .hover(|style| style.bg(colors.accent))
                    .child(div().w(px(10.)).child(if entry.checked { "✓" } else { "" }))
                    .child(entry.label.clone())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.menu = None;
                        action(this, window, cx);
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();
        Some(
            deferred(
                anchored().position(*position).snap_to_window_with_margin(px(8.)).child(
                    div()
                        .id("popup-menu")
                        .occlude()
                        .min_w(px(160.))
                        .max_h(px(420.))
                        .overflow_y_scroll()
                        .p(px(4.))
                        .rounded(px(6.))
                        .bg(colors.popover)
                        .text_color(colors.popover_foreground)
                        .border_1()
                        .border_color(colors.border)
                        .shadow_md()
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.menu = None;
                            cx.notify();
                        }))
                        .children(items),
                ),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }

    // ---------------------------------------------------------------------
    // File commands
    // ---------------------------------------------------------------------

    /// Asks for paths with the system picker, falling back to a typed path
    /// when there's none (e.g. no xdg-desktop-portal).
    pub(crate) fn ask_for_paths(&mut self, purpose: PathPurpose, cx: &mut Context<Self>) {
        let title: SharedString = match purpose {
            PathPurpose::Import => "Import media".into(),
            PathPurpose::Open => "Open project".into(),
            PathPurpose::SaveAs => "Save project as".into(),
            PathPurpose::ExportTo => "Export to".into(),
            PathPurpose::Subtitles => "Import subtitles (.srt, .ass)".into(),
        };
        if std::env::var_os("OPENCUT_NO_FILE_PICKER").is_some() {
            self.dialog = Some(Dialog::Path { title, purpose });
            cx.notify();
            return;
        }
        let saving = matches!(purpose, PathPurpose::SaveAs | PathPurpose::ExportTo);
        let task = cx.spawn(async move |this, cx| {
            let picked: Result<Option<Vec<PathBuf>>, ()> = if saving {
                let receiver = cx.update(|cx| {
                    let dir = dirs::home_dir().unwrap_or_default();
                    cx.prompt_for_new_path(&dir, None)
                });
                match receiver {
                    Ok(receiver) => match receiver.await {
                        Ok(Ok(path)) => Ok(path.map(|p| vec![p])),
                        _ => Err(()),
                    },
                    Err(_) => Err(()),
                }
            } else {
                let receiver = cx.update(|cx| {
                    cx.prompt_for_paths(gpui::PathPromptOptions {
                        files: true,
                        directories: false,
                        multiple: purpose == PathPurpose::Import,
                        prompt: None,
                    })
                });
                match receiver {
                    Ok(receiver) => match receiver.await {
                        Ok(Ok(paths)) => Ok(paths),
                        _ => Err(()),
                    },
                    Err(_) => Err(()),
                }
            };
            let _ = this.update(cx, |this, cx| match picked {
                Ok(Some(paths)) => this.paths_chosen(purpose, paths, cx),
                Ok(None) => {}
                Err(()) => {
                    this.dialog = Some(Dialog::Path { title, purpose });
                    cx.notify();
                }
            });
        });
        task.detach();
    }

    pub(crate) fn paths_chosen(&mut self, purpose: PathPurpose, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let Some(first) = paths.first().cloned() else { return };
        match purpose {
            PathPurpose::Import => self.editor.update(cx, |editor, cx| editor.import_paths(paths, cx)),
            PathPurpose::Subtitles => self.editor.update(cx, |editor, cx| editor.import_subtitles(&first, cx)),
            PathPurpose::Open => self.open_project(first, cx),
            PathPurpose::SaveAs => self.editor.update(cx, |editor, cx| editor.save_as(first, cx)),
            PathPurpose::ExportTo => {
                self.dialog = Some(Dialog::Export);
                self.editor.update(cx, |editor, cx| editor.start_export(first, cx));
            }
        }
        cx.notify();
    }

    pub(crate) fn open_project(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        match crate::storage::load(&path) {
            Ok(project) => {
                let editor = crate::state::new_project_entity(project, Some(path), cx);
                self.set_editor(editor, cx);
            }
            Err(error) => self.editor.update(cx, |editor, cx| editor.set_status(error, true, cx)),
        }
    }

    pub(crate) fn new_project(&mut self, cx: &mut Context<Self>) {
        let count = crate::storage::recent_projects().len() + 1;
        let project = editor::Project::new(format!("Project {count}"));
        let editor = crate::state::new_project_entity(project, None, cx);
        editor.update(cx, |editor, cx| editor.save(cx));
        self.set_editor(editor, cx);
        self.dialog = Some(Dialog::ProjectSettings);
    }

    // ---------------------------------------------------------------------
    // Actions
    // ---------------------------------------------------------------------

    /// Takes keyboard focus back from text fields so shortcuts work.
    pub(crate) fn focus_editor(&self, window: &mut Window) {
        window.focus(&self.focus_handle);
    }

    /// "Connect to Claude Code": starts the MCP server and registers it
    /// with `claude mcp add`.
    pub(crate) fn connect_claude_code(&mut self, cx: &mut Context<Self>) {
        let mut settings = crate::mcp::McpSettings::load();
        if let Err(error) = crate::mcp::start(&settings, self.mcp_calls.clone()) {
            self.mcp_message = Some((format!("Couldn't start the MCP server: {error}"), true));
            cx.notify();
            return;
        }
        settings.enabled = true;
        settings.save();
        self.mcp_message = Some(("Connecting…".into(), false));
        cx.notify();
        let task = cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { crate::mcp::connect_claude_code(&settings) }).await;
            let _ = this.update(cx, |this, cx| {
                this.mcp_message = Some(match result {
                    Ok(message) => (message, false),
                    Err(message) => (message, true),
                });
                cx.notify();
            });
        });
        task.detach();
    }

    pub(crate) fn disconnect_claude_code(&mut self, cx: &mut Context<Self>) {
        let mut settings = crate::mcp::McpSettings::load();
        settings.enabled = false;
        settings.save();
        self.mcp_message = Some(match crate::mcp::disconnect_claude_code() {
            Ok(()) => ("Disconnected from Claude Code. The server stops when OpenCut quits.".into(), false),
            Err(error) => (error, true),
        });
        cx.notify();
    }

    fn with_editor(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Editor, &mut Context<Editor>)) {
        self.editor.update(cx, f);
    }
}

impl Focusable for Workspace {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = window.theme().colors;
        // Free images the preview has replaced.
        let stale: Vec<_> = self.editor.update(cx, |editor, _| std::mem::take(&mut editor.stale_images));
        for image in stale {
            let _ = window.drop_image(image);
        }
        let header = header::render(self, window, cx);
        let assets = assets::render(self, window, cx);
        let preview = preview::render(self, window, cx);
        let inspector = inspector::render(self, window, cx);
        let timeline = timeline::render(self, window, cx);
        let menu = self.render_menu(window, cx);
        let dialog = dialogs::render(self, window, cx);
        let status = self.editor.read(cx).status.clone();

        div()
            .id("workspace")
            .key_context(EDITOR_CONTEXT)
            .track_focus(&self.focus_handle)
            .size_full()
            .flex()
            .flex_col()
            .bg(colors.background)
            .text_color(colors.foreground)
            .text_size(px(12.))
            .font_family(".SystemUIFont")
            .on_action(cx.listener(|this, _: &TogglePlay, _, cx| this.with_editor(cx, |e, cx| e.toggle_play(cx))))
            .on_action(cx.listener(|this, _: &SeekForward, _, cx| this.with_editor(cx, |e, cx| e.step_seconds(1.0, cx))))
            .on_action(cx.listener(|this, _: &SeekBackward, _, cx| this.with_editor(cx, |e, cx| e.step_seconds(-1.0, cx))))
            .on_action(cx.listener(|this, _: &FrameStepForward, _, cx| this.with_editor(cx, |e, cx| e.step_frames(1, cx))))
            .on_action(cx.listener(|this, _: &FrameStepBackward, _, cx| this.with_editor(cx, |e, cx| e.step_frames(-1, cx))))
            .on_action(cx.listener(|this, _: &JumpForward, _, cx| this.with_editor(cx, |e, cx| e.step_seconds(5.0, cx))))
            .on_action(cx.listener(|this, _: &JumpBackward, _, cx| this.with_editor(cx, |e, cx| e.step_seconds(-5.0, cx))))
            .on_action(cx.listener(|this, _: &GotoStart, _, cx| this.with_editor(cx, |e, cx| e.seek(editor::MediaTime::ZERO, cx))))
            .on_action(cx.listener(|this, _: &GotoEnd, _, cx| {
                this.with_editor(cx, |e, cx| {
                    let end = e.duration();
                    e.seek(end, cx)
                })
            }))
            .on_action(cx.listener(|this, _: &Split, _, cx| this.with_editor(cx, |e, cx| e.split(RetainSide::Both, cx))))
            .on_action(cx.listener(|this, _: &SplitLeft, _, cx| this.with_editor(cx, |e, cx| e.split(RetainSide::Right, cx))))
            .on_action(cx.listener(|this, _: &SplitRight, _, cx| this.with_editor(cx, |e, cx| e.split(RetainSide::Left, cx))))
            .on_action(cx.listener(|this, _: &DeleteSelected, _, cx| this.with_editor(cx, |e, cx| e.delete_selected(cx))))
            .on_action(cx.listener(|this, _: &CopySelected, _, cx| this.with_editor(cx, |e, cx| e.copy_selected(cx))))
            .on_action(cx.listener(|this, _: &PasteCopied, _, cx| this.with_editor(cx, |e, cx| e.paste(cx))))
            .on_action(cx.listener(|this, _: &ToggleSnapping, _, cx| {
                this.with_editor(cx, |e, cx| {
                    e.snapping = !e.snapping;
                    let state = if e.snapping { "on" } else { "off" };
                    e.set_status(format!("Snapping {state}"), false, cx);
                })
            }))
            .on_action(cx.listener(|this, _: &ToggleRipple, _, cx| {
                this.with_editor(cx, |e, cx| {
                    e.ripple = !e.ripple;
                    let state = if e.ripple { "on" } else { "off" };
                    e.set_status(format!("Ripple editing {state}"), false, cx);
                })
            }))
            .on_action(cx.listener(|this, _: &SelectAll, _, cx| this.with_editor(cx, |e, cx| e.select_all(cx))))
            .on_action(cx.listener(|this, _: &CancelInteraction, _, cx| {
                this.menu = None;
                this.dialog = None;
                this.timeline.drag = None;
                this.preview.drag = None;
                this.with_editor(cx, |e, cx| e.deselect_all(cx));
            }))
            .on_action(cx.listener(|this, _: &DuplicateSelected, _, cx| this.with_editor(cx, |e, cx| e.duplicate_selected(cx))))
            .on_action(cx.listener(|this, _: &Undo, _, cx| this.with_editor(cx, |e, cx| e.undo(cx))))
            .on_action(cx.listener(|this, _: &Redo, _, cx| this.with_editor(cx, |e, cx| e.redo(cx))))
            .on_action(cx.listener(|this, _: &ToggleBookmark, _, cx| this.with_editor(cx, |e, cx| e.toggle_bookmark(cx))))
            .on_action(cx.listener(|this, _: &ToggleMutedSelected, _, cx| this.with_editor(cx, |e, cx| e.toggle_selected_muted(cx))))
            .on_action(cx.listener(|this, _: &ToggleHiddenSelected, _, cx| this.with_editor(cx, |e, cx| e.toggle_selected_hidden(cx))))
            .on_action(cx.listener(|this, _: &ToggleSourceAudio, _, cx| this.with_editor(cx, |e, cx| e.toggle_source_audio(cx))))
            .on_action(cx.listener(|this, _: &Save, _, cx| {
                this.with_editor(cx, |e, cx| {
                    e.save(cx);
                    let path = e.project_path.display().to_string();
                    e.set_status(format!("Saved {path}"), false, cx);
                })
            }))
            .on_action(cx.listener(|this, _: &SaveAs, _, cx| this.ask_for_paths(PathPurpose::SaveAs, cx)))
            .on_action(cx.listener(|this, _: &OpenProject, _, cx| this.ask_for_paths(PathPurpose::Open, cx)))
            .on_action(cx.listener(|this, _: &NewProject, _, cx| this.new_project(cx)))
            .on_action(cx.listener(|this, _: &ImportMedia, _, cx| this.ask_for_paths(PathPurpose::Import, cx)))
            .on_action(cx.listener(|this, _: &ExportProject, _, cx| {
                this.dialog = Some(Dialog::Export);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ZoomIn, _, cx| this.with_editor(cx, |e, cx| e.set_zoom(e.zoom * 1.25, cx))))
            .on_action(cx.listener(|this, _: &ZoomOut, _, cx| this.with_editor(cx, |e, cx| e.set_zoom(e.zoom / 1.25, cx))))
            .on_action(cx.listener(|this, _: &Quit, _, cx| {
                this.with_editor(cx, |e, cx| {
                    if e.dirty {
                        e.save(cx);
                    }
                });
                cx.quit();
            }))
            // Drags that leave the panel they started in keep tracking here.
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                timeline::on_mouse_move(this, event, window, cx);
                preview::on_mouse_move(this, event, window, cx);
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, event: &MouseUpEvent, window, cx| {
                timeline::on_mouse_up(this, event, window, cx);
                preview::on_mouse_up(this, event, window, cx);
            }))
            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, _, cx| {
                let paths = paths.paths().to_vec();
                this.with_editor(cx, |e, cx| e.import_paths(paths, cx));
            }))
            .child(header)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h(px(0.))
                    .border_b_1()
                    .border_color(colors.border)
                    .child(assets)
                    .child(preview)
                    .child(inspector),
            )
            .child(timeline)
            .when_some(status, |this, (message, error)| {
                this.child(
                    div()
                        .id("status-bar")
                        .h(px(22.))
                        .px(px(10.))
                        .flex()
                        .items_center()
                        .text_xs()
                        .bg(colors.card)
                        .border_t_1()
                        .border_color(colors.border)
                        .text_color(if error { colors.destructive } else { colors.muted_foreground })
                        .child(message),
                )
            })
            .children(menu)
            .children(dialog)
    }
}
