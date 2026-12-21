//! The editor window (`components/editor/`): header, assets, preview,
//! properties and timeline, plus key bindings, popups and dialogs.

mod assets;
pub(crate) mod icons;
mod dialogs;
#[cfg(test)]
mod draw_tests;
mod header;
mod inspector;
mod mcp_tools;
pub(crate) mod motion;
mod panels;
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
use icons::Icon;
use panels::{PanelKind, Panels};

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
        SelectionTool,
        RazorTool,
        ToggleLink,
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
        KeyBinding::new("v", SelectionTool, keys),
        KeyBinding::new("c", RazorTool, keys),
        KeyBinding::new("ctrl-l", ToggleLink, keys),
        KeyBinding::new("cmd-l", ToggleLink, keys),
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

/// Simple hides the pro tools (razor, ripple, track controls, masks,
/// effects, keyframes…); Advanced shows everything.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, serde::Serialize, serde::Deserialize)]
pub(crate) enum EditMode {
    #[default]
    Simple,
    Advanced,
}

impl EditMode {
    fn file() -> PathBuf {
        crate::storage::data_dir().join("edit-mode.json")
    }

    fn load() -> Self {
        std::fs::read_to_string(Self::file()).ok().and_then(|json| serde_json::from_str(&json).ok()).unwrap_or_default()
    }

    fn save(self) {
        if let Ok(json) = serde_json::to_string(&self) {
            let _ = std::fs::write(Self::file(), json);
        }
    }

    pub(crate) fn advanced(self) -> bool {
        self == EditMode::Advanced
    }
}

type MenuAction = Rc<dyn Fn(&mut Workspace, &mut Window, &mut Context<Workspace>)>;

/// One entry of a popup menu.
pub(crate) struct MenuEntry {
    pub label: SharedString,
    pub checked: bool,
    pub action: MenuAction,
    /// A shortcut shown on the right.
    pub hint: Option<SharedString>,
    /// Draws a line instead of an item.
    pub separator: bool,
}

impl MenuEntry {
    pub(crate) fn new(label: impl Into<SharedString>, checked: bool, action: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static) -> Self {
        Self { label: label.into(), checked, action: Rc::new(action), hint: None, separator: false }
    }

    pub(crate) fn separator() -> Self {
        Self { separator: true, ..Self::new("", false, |_, _, _| {}) }
    }

    pub(crate) fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = Some(hint.into());
        self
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
    ImportFolder,
    Open,
    SaveAs,
    ExportTo,
    Subtitles,
}

pub(crate) struct Workspace {
    pub editor: Entity<Editor>,
    panels: Panels,
    focus_handle: FocusHandle,
    inputs: HashMap<String, Entity<TextInput>>,
    input_handlers: HashMap<String, SubmitHandler>,
    change_handlers: HashMap<String, SubmitHandler>,
    _subscriptions: Vec<Subscription>,
    pub menu: Option<(Point<Pixels>, Vec<MenuEntry>)>,
    pub dialog: Option<Dialog>,
    pub assets_tab: assets::Tab,
    pub sticker_filter: String,
    pub library: crate::media_library::LibraryView,
    pub timeline: timeline::TimelineState,
    pub preview: preview::PreviewState,
    pub uniform_scale: bool,
    pub mcp_calls: async_channel::Sender<crate::mcp::ToolCall>,
    pub mcp_message: Option<(String, bool)>,
    pub mode: EditMode,
    /// The zoom level an animated zoom is heading for.
    zoom_target: Option<f64>,
}

impl Workspace {
    pub(crate) fn new(editor: Entity<Editor>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle);
        let subscriptions = Self::watch(&editor, cx);
        let panels = Panels::new(cx);
        cx.observe_self(|this, cx| this.panels.redraw_all(cx)).detach();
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
            panels,
            focus_handle,
            inputs: HashMap::new(),
            input_handlers: HashMap::new(),
            change_handlers: HashMap::new(),
            _subscriptions: subscriptions,
            menu: None,
            dialog: None,
            assets_tab: assets::Tab::Media,
            sticker_filter: String::new(),
            library: crate::media_library::LibraryView::load(),
            timeline: timeline::TimelineState::default(),
            preview: preview::PreviewState::default(),
            uniform_scale: true,
            mcp_calls,
            mcp_message,
            mode: EditMode::load(),
            zoom_target: None,
        }
    }

    fn watch(editor: &Entity<Editor>, cx: &mut Context<Self>) -> Vec<Subscription> {
        vec![cx.observe(editor, |_, _, cx| cx.notify()), cx.subscribe(editor, panels::on_editor_event)]
    }

    /// Replaces the open project.
    pub(crate) fn set_editor(&mut self, editor: Entity<Editor>, cx: &mut Context<Self>) {
        self.editor.update(cx, |old, cx| {
            if old.dirty {
                old.save(cx);
            }
            old.pause(cx);
        });
        self._subscriptions = Self::watch(&editor, cx);
        self.editor = editor;
        self.inputs.clear();
        self.input_handlers.clear();
        self.change_handlers.clear();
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
                    let (handlers, text) = match event {
                        TextInputEvent::Submit(text) => (&this.input_handlers, text),
                        TextInputEvent::Changed(text) => (&this.change_handlers, text),
                    };
                    if let Some(handler) = handlers.get(&key_owned).cloned() {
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

    /// A text field that reports every keystroke, for search boxes.
    pub(crate) fn live_text_field(
        &mut self,
        key: &str,
        value: &str,
        placeholder: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
        on_change: impl Fn(&mut Workspace, String, &mut Window, &mut Context<Workspace>) + 'static,
    ) -> Entity<TextInput> {
        let on_change: SubmitHandler = Rc::new(on_change);
        self.change_handlers.insert(key.to_string(), on_change.clone());
        self.text_field(key, value, placeholder, window, cx, move |this, text, window, cx| on_change(this, text, window, cx))
    }

    pub(crate) fn set_mode(&mut self, mode: EditMode, cx: &mut Context<Self>) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        mode.save();
        if !mode.advanced() {
            // Tools that Simple hides fall back to what it shows.
            self.timeline.tool = timeline::Tool::Selection;
            if !assets::Tab::SIMPLE.contains(&self.assets_tab) {
                self.assets_tab = assets::Tab::Media;
            }
        }
        cx.notify();
    }

    pub(crate) fn zoom_target(&self) -> Option<f64> {
        self.zoom_target
    }

    /// Zooms the timeline to `target` over a few frames, keeping `anchor`
    /// (seconds) under the same x as it was (or the left edge with `None`
    /// and `scroll_to`).
    pub(crate) fn animate_zoom(&mut self, target: f64, anchor: Option<(f64, f64)>, scroll_to: Option<f64>, cx: &mut Context<Self>) {
        let target = target.clamp(crate::state::ZOOM_MIN, crate::state::ZOOM_MAX);
        let (from_zoom, from_scroll) = {
            let editor = self.editor.read(cx);
            (editor.zoom, editor.scroll_x)
        };
        self.zoom_target = Some(target);
        let steps = 10;
        let frame = motion::BASE / steps;
        cx.spawn(async move |this, cx| {
            for step in 1..=steps {
                cx.background_executor().timer(frame).await;
                let t = motion::ease_out(step as f32 / steps as f32) as f64;
                let alive = this.update(cx, |this, cx| {
                    // A newer zoom took over.
                    if this.zoom_target != Some(target) {
                        return false;
                    }
                    let zoom = from_zoom * (target / from_zoom).powf(t);
                    this.editor.update(cx, |editor, cx| {
                        editor.set_zoom(zoom, cx);
                        if let Some((seconds, x)) = anchor {
                            editor.scroll_x = (seconds * editor.pixels_per_second() - x).max(0.0);
                        } else if let Some(to) = scroll_to {
                            editor.scroll_x = from_scroll + (to - from_scroll) * t;
                        }
                    });
                    if step == steps {
                        this.zoom_target = None;
                    }
                    true
                });
                if !matches!(alive, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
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
                if entry.separator {
                    return div().h(px(1.)).mx(px(6.)).my(px(4.)).bg(colors.border).into_any_element();
                }
                let action = entry.action.clone();
                div()
                    .id(("menu-item", index))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(8.))
                    .h(px(26.))
                    .rounded(px(5.))
                    .text_xs()
                    .cursor_pointer()
                    .hover(|style| style.bg(colors.foreground.opacity(0.08)))
                    .child(div().w(px(12.)).flex_none().when(entry.checked, |d| d.child(icons::icon(Icon::Check, 12.0, colors.foreground))))
                    .child(div().flex_1().whitespace_nowrap().child(entry.label.clone()))
                    .when_some(entry.hint.clone(), |d, hint| d.child(div().pl(px(16.)).text_color(colors.muted_foreground).child(hint)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.menu = None;
                        action(this, window, cx);
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();
        let panel = div()
            .id("popup-menu")
            .occlude()
            .min_w(px(180.))
            .max_h(px(420.))
            .overflow_y_scroll()
            .p(px(4.))
            .rounded(px(8.))
            .bg(colors.popover)
            .text_color(colors.popover_foreground)
            .border_1()
            .border_color(colors.border)
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.menu = None;
                cx.notify();
            }))
            .children(items);
        let key = SharedString::from(format!("menu-in-{:.0}-{:.0}", f32::from(position.x), f32::from(position.y)));
        Some(
            deferred(anchored().position(*position).snap_to_window_with_margin(px(8.)).child(motion::rise_in(panel, key, -4.0, motion::FAST)))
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
            PathPurpose::ImportFolder => "Import a folder of media".into(),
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
                        files: purpose != PathPurpose::ImportFolder,
                        // macOS pickers can return files and folders together.
                        directories: purpose == PathPurpose::ImportFolder || (purpose == PathPurpose::Import && cfg!(target_os = "macos")),
                        multiple: matches!(purpose, PathPurpose::Import | PathPurpose::ImportFolder),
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
            PathPurpose::Import | PathPurpose::ImportFolder => self.editor.update(cx, |editor, cx| editor.import_paths(paths, cx)),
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

    /// The latest status message, floating above the timeline. It rises
    /// in, waits, then fades out (the editor clears it).
    fn render_toast(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let editor = self.editor.read(cx);
        let (message, error) = editor.status.clone()?;
        let (seq, leaving) = (editor.status_seq, editor.status_leaving);
        let colors = window.theme().colors;
        let bubble = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .max_w(px(560.))
            .px(px(12.))
            .py(px(7.))
            .rounded(px(8.))
            .bg(colors.popover)
            .border_1()
            .border_color(if error { colors.destructive.opacity(0.5) } else { colors.border })
            .shadow_lg()
            .text_xs()
            .text_color(colors.popover_foreground)
            .child(div().size(px(6.)).flex_none().rounded_full().bg(if error { colors.destructive } else { colors.chart_2 }))
            .child(message);
        let bubble = if leaving {
            gpui::AnimationExt::with_animation(bubble, SharedString::from(format!("toast-out-{seq}")), gpui::Animation::new(crate::state::STATUS_FADE).with_easing(motion::ease_out), |b, t| {
                b.relative().top(px(6.0 * t)).opacity(1.0 - t)
            })
            .into_any_element()
        } else {
            motion::rise_in(bubble, SharedString::from(format!("toast-in-{seq}")), 10.0, motion::BASE).into_any_element()
        };
        Some(
            deferred(div().absolute().left_0().right_0().bottom(px(20.)).flex().justify_center().child(bubble))
                .with_priority(0)
                .into_any_element(),
        )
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
        let menu = self.render_menu(window, cx);
        let dialog = dialogs::render(self, window, cx);
        let toast = self.render_toast(window, cx);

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
            .on_action(cx.listener(|this, _: &SelectionTool, _, cx| {
                this.timeline.tool = timeline::Tool::Selection;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &RazorTool, _, cx| {
                this.timeline.tool = timeline::Tool::Razor;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToggleLink, _, cx| this.with_editor(cx, |e, cx| e.toggle_link(cx))))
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
            .on_action(cx.listener(|this, _: &ZoomIn, _, cx| timeline::zoom_by(this, 1.25, cx)))
            .on_action(cx.listener(|this, _: &ZoomOut, _, cx| timeline::zoom_by(this, 1.0 / 1.25, cx)))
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
            .child(self.panels.element(PanelKind::Header))
            // Panels are rounded cards on the window background.
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.))
                    .gap(px(6.))
                    .px(px(6.))
                    .pb(px(6.))
                    .child(div().flex().flex_1().min_h(px(0.)).gap(px(6.)).children([PanelKind::Assets, PanelKind::Preview, PanelKind::Inspector].map(|kind| self.panels.element(kind))))
                    .child(div().relative().h(px(340.)).flex_none().children([PanelKind::Timeline, PanelKind::Playhead].map(|kind| self.panels.element(kind)))),
            )
            .children(toast)
            .children(menu)
            .children(dialog)
    }
}
