//! Dialogs: export (`components/editor/export-button.tsx`), project settings
//! (`panels/assets/views/settings/`), typed paths and the shortcut list.

use std::path::PathBuf;

use editor::{Background, CanvasSize, CanvasSizeMode, FrameRate};
use gpui::{AnimationExt, AnyElement, Context, Focusable, SharedString, Window, deferred, div, prelude::*, px};
use media::encode::{ExportFormat, Quality};

use super::widgets::{button, color_swatch, css_to_hsla, muted_text, primary_button, row, section, toggle_button};
use super::{Dialog, PathPurpose, Workspace, motion};
use crate::state::ExportStatus;
use crate::theme::ActiveTheme;

fn frame(title: &str, body: AnyElement, window: &mut Window, cx: &mut Context<Workspace>) -> AnyElement {
    let colors = window.theme().colors;
    let card = div()
        .id("dialog")
        .w(px(460.))
        .max_h(px(640.))
        .overflow_y_scroll()
        .rounded(px(12.))
        .bg(colors.popover)
        .border_1()
        .border_color(colors.border)
        .shadow_lg()
        .child(
            div()
                .flex()
                .items_center()
                .px(px(16.))
                .py(px(12.))
                .border_b_1()
                .border_color(colors.border)
                .child(div().flex_1().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).child(title.to_string()))
                .child(super::icons::tool_button("dialog-close", super::icons::Icon::Close, "Close (Esc)", false, window).on_click(cx.listener(|this, _, _, cx| {
                    this.dialog = None;
                    cx.notify();
                }))),
        )
        .child(body);
    let key = SharedString::from(format!("dialog-{title}"));
    let backdrop = div()
        .id("dialog-backdrop")
        .absolute()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .occlude()
        .child(motion::rise_in(card, SharedString::from(format!("{key}-card")), 12.0, motion::BASE));
    let shade = gpui::black().opacity(0.5);
    deferred(backdrop.with_animation(key, gpui::Animation::new(motion::FAST).with_easing(motion::ease_out), move |d, t| d.bg(shade.opacity(shade.a * t))))
        .with_priority(1)
        .into_any_element()
}

pub(super) fn render(this: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) -> Option<AnyElement> {
    let dialog = this.dialog.as_ref()?;
    Some(match dialog {
        Dialog::Export => {
            let body = export(this, window, cx);
            frame("Export", body, window, cx)
        }
        Dialog::Path { title, purpose } => {
            let (title, purpose) = (title.clone(), *purpose);
            let body = path_prompt(this, purpose, window, cx);
            frame(&title, body, window, cx)
        }
        Dialog::ProjectSettings => {
            let body = project_settings(this, window, cx);
            frame("Project settings", body, window, cx)
        }
        Dialog::Shortcuts => {
            let body = shortcuts(window);
            frame("Keyboard shortcuts", body, window, cx)
        }
    })
}

fn export(this: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) -> AnyElement {
    let colors = window.theme().colors;
    let editor = this.editor.read(cx);
    let settings = editor.export_settings.clone();
    let status = editor.export_status.clone();
    let (width, height) = engine::export::export_size(&editor.project);
    let canvas = editor.project.settings.canvas_size;
    let default_path = editor.default_export_path();
    // Keep what the user typed; start from the default.
    let current_path = this.inputs.get("export-path").map(|input| input.read(cx).text()).unwrap_or_else(|| default_path.display().to_string());
    let path_input = this.text_field("export-path", &current_path, "Output file", window, cx, |_, _, _, _| {});
    let mut formats = div().flex().gap(px(4.));
    for (format, label) in [(ExportFormat::Mp4, "MP4 (H.264 + AAC)"), (ExportFormat::WebM, "WebM (AV1 + Opus)")] {
        formats = formats.child(toggle_button(SharedString::from(format!("format-{label}")), label, settings.format == format, window).on_click(cx.listener(move |this, _, _, cx| {
            this.editor.update(cx, |editor, cx| {
                editor.export_settings.format = format;
                cx.notify();
            });
            // Swap the extension in the path field.
            if let Some(input) = this.inputs.get("export-path").cloned() {
                input.update(cx, |input, cx| {
                    let path = PathBuf::from(input.text()).with_extension(format.extension());
                    input.force_text(path.display().to_string(), cx);
                });
            }
        })));
    }
    let mut qualities = div().flex().gap(px(4.));
    for quality in Quality::ALL {
        qualities = qualities.child(toggle_button(SharedString::from(format!("quality-{}", quality.label())), quality.label(), settings.quality == quality, window).on_click(cx.listener(move |this, _, _, cx| {
            this.editor.update(cx, |editor, cx| {
                editor.export_settings.quality = quality;
                cx.notify();
            })
        })));
    }
    let include_audio = settings.include_audio;
    let size_note = if (width, height) != (canvas.width, canvas.height) {
        format!("{width}×{height} (rounded from {}×{} to even dimensions for the encoder)", canvas.width, canvas.height)
    } else {
        format!("{width}×{height}")
    };
    let mut body = div()
        .flex()
        .flex_col()
        .child(
            section("Output", window)
                .child(row("Format", window).child(formats))
                .child(row("Quality", window).child(qualities))
                .child(row("Audio", window).child(toggle_button("include-audio", if include_audio { "Included" } else { "None" }, include_audio, window).on_click(cx.listener(move |this, _, _, cx| {
                    this.editor.update(cx, |editor, cx| {
                        editor.export_settings.include_audio = !include_audio;
                        cx.notify();
                    })
                }))))
                .child(row("Size", window).child(muted_text(size_note, window)))
                .child(row("File", window).child(div().flex_1().child(path_input.clone())))
                .child(div().flex().gap(px(4.)).child(button("browse-export", "Browse…", window).on_click(cx.listener(|this, _, _, cx| this.ask_for_paths(PathPurpose::ExportTo, cx))))),
        );
    let actions = match &status {
        ExportStatus::Running { progress } => {
            let percent = (progress * 100.0).round();
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .p(px(14.))
                .child(div().text_xs().child(format!("Exporting… {percent}%")))
                .child(div().h(px(6.)).w_full().rounded(px(3.)).bg(colors.muted).child(div().h_full().rounded(px(3.)).bg(colors.primary).w(gpui::relative(*progress))))
                .child(button("cancel-export", "Cancel", window).on_click(cx.listener(|this, _, _, cx| this.editor.update(cx, |editor, _| editor.cancel_export()))))
        }
        other => {
            let message = match other {
                ExportStatus::Done { path } => Some((format!("Exported {}", path.display()), false)),
                ExportStatus::Failed { message } => Some((format!("Export failed: {message}"), true)),
                ExportStatus::Cancelled => Some(("Export cancelled".to_string(), false)),
                _ => None,
            };
            let input = path_input.clone();
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .p(px(14.))
                .when_some(message, |d, (message, error)| d.child(div().text_xs().text_color(if error { colors.destructive } else { colors.foreground }).child(message)))
                .child(primary_button("start-export", "Export", window).on_click(cx.listener(move |this, _, _, cx| {
                    let path = PathBuf::from(input.read(cx).text().trim());
                    if path.as_os_str().is_empty() {
                        return;
                    }
                    this.editor.update(cx, |editor, cx| editor.start_export(path, cx));
                })))
        }
    };
    body = body.child(actions);
    body.into_any_element()
}

fn path_prompt(this: &mut Workspace, purpose: PathPurpose, window: &mut Window, cx: &mut Context<Workspace>) -> AnyElement {
    let hint = match purpose {
        PathPurpose::Import => "One or more file or folder paths, separated by ;",
        PathPurpose::ImportFolder => "One or more folder paths, separated by ;",
        PathPurpose::Open => "Path to a .opencut project",
        PathPurpose::SaveAs => "Where to save the project",
        PathPurpose::ExportTo => "Output video file",
        PathPurpose::Subtitles => "Path to a .srt or .ass file",
    };
    let input = this.text_field(&format!("path-{purpose:?}"), "", hint, window, cx, move |this, value, _, cx| {
        let paths: Vec<PathBuf> = value.split(';').map(str::trim).filter(|p| !p.is_empty()).map(|p| PathBuf::from(shellexpand(p))).collect();
        if paths.is_empty() {
            return;
        }
        this.dialog = None;
        this.paths_chosen(purpose, paths, cx);
    });
    let focus = input.read(cx).focus_handle(cx);
    window.focus(&focus);
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .p(px(14.))
        .child(muted_text(format!("{hint}. Press Enter to confirm."), window))
        .child(input)
        .into_any_element()
}

fn shellexpand(path: &str) -> String {
    match (path.strip_prefix("~/"), dirs::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest).display().to_string(),
        _ => path.to_string(),
    }
}

/// Project settings: canvas, frame rate and background (also the assets
/// panel's Settings tab).
pub(super) fn project_settings(this: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) -> AnyElement {
    let editor = this.editor.read(cx);
    let settings = editor.project.settings.clone();
    let canvas = settings.canvas_size;
    let mut presets = div().flex().flex_wrap().gap(px(4.));
    for preset in editor::CANVAS_PRESETS {
        let label = format!("{}×{}", preset.width, preset.height);
        presets = presets.child(toggle_button(SharedString::from(format!("canvas-{label}")), label, canvas == preset, window).on_click(cx.listener(move |this, _, _, cx| {
            this.editor.update(cx, |editor, cx| {
                editor.update_settings("Canvas size", cx, |s| {
                    s.canvas_size = preset;
                    s.canvas_size_mode = Some(CanvasSizeMode::Preset);
                })
            })
        })));
    }
    let width = this.text_field("canvas-width", &canvas.width.to_string(), "Width", window, cx, |this, value, _, cx| {
        if let Ok(width) = value.trim().parse::<u32>() {
            this.editor.update(cx, |editor, cx| {
                editor.update_settings("Canvas size", cx, |s| {
                    s.canvas_size = CanvasSize { width: width.clamp(16, 8192), height: s.canvas_size.height };
                    s.canvas_size_mode = Some(CanvasSizeMode::Custom);
                    s.last_custom_canvas_size = Some(s.canvas_size);
                })
            })
        }
    });
    let height = this.text_field("canvas-height", &canvas.height.to_string(), "Height", window, cx, |this, value, _, cx| {
        if let Ok(height) = value.trim().parse::<u32>() {
            this.editor.update(cx, |editor, cx| {
                editor.update_settings("Canvas size", cx, |s| {
                    s.canvas_size = CanvasSize { width: s.canvas_size.width, height: height.clamp(16, 8192) };
                    s.canvas_size_mode = Some(CanvasSizeMode::Custom);
                    s.last_custom_canvas_size = Some(s.canvas_size);
                })
            })
        }
    });
    let mut fps = div().flex().flex_wrap().gap(px(4.));
    for value in editor::FPS_PRESETS {
        let rate = FrameRate::new(value, 1);
        fps = fps.child(toggle_button(SharedString::from(format!("fps-{value}")), format!("{value} fps"), settings.fps == rate, window).on_click(cx.listener(move |this, _, _, cx| {
            this.editor.update(cx, |editor, cx| editor.update_settings("Frame rate", cx, |s| s.fps = rate))
        })));
    }
    // Background (`settings/background.tsx`).
    let (color, blur) = match &settings.background {
        Background::Color { color } => (Some(color.clone()), None),
        Background::Blur { blur_intensity } => (None, Some(*blur_intensity)),
    };
    let mut swatches = div().flex().flex_wrap().gap(px(3.));
    for (index, swatch) in raster::gradients::SOLID_COLORS.iter().step_by(6).chain(["transparent"].iter()).enumerate() {
        let swatch = swatch.to_string();
        let selected = color.as_deref() == Some(swatch.as_str());
        swatches = swatches.child(color_swatch(SharedString::from(format!("bg-{index}")), css_to_hsla(&swatch), selected, window).on_click(cx.listener(move |this, _, _, cx| {
            let swatch = swatch.clone();
            this.editor.update(cx, |editor, cx| editor.update_settings("Background", cx, move |s| s.background = Background::Color { color: swatch }))
        })));
    }
    let mut gradients = div().flex().flex_wrap().gap(px(3.));
    for (index, preset) in raster::gradients::pattern_presets().into_iter().enumerate() {
        let css = preset.css.to_string();
        let selected = color.as_deref() == Some(css.as_str());
        gradients = gradients.child(toggle_button(SharedString::from(format!("gradient-{index}")), preset.name, selected, window).on_click(cx.listener(move |this, _, _, cx| {
            let css = css.clone();
            this.editor.update(cx, |editor, cx| editor.update_settings("Background", cx, move |s| s.background = Background::Color { color: css }))
        })));
    }
    let hex = this.text_field("background-color", color.as_deref().unwrap_or(""), "CSS colour or gradient", window, cx, |this, value, _, cx| {
        let value = value.trim().to_string();
        if editor::color::parse_color(&value).is_some() || raster::gradients::is_gradient(&value) {
            this.editor.update(cx, |editor, cx| editor.update_settings("Background", cx, move |s| s.background = Background::Color { color: value }))
        }
    });
    let mut blurs = div().flex().gap(px(4.));
    for (label, intensity) in editor::BACKGROUND_BLUR_PRESETS {
        blurs = blurs.child(toggle_button(SharedString::from(format!("blur-{label}")), label, blur == Some(intensity), window).on_click(cx.listener(move |this, _, _, cx| {
            this.editor.update(cx, |editor, cx| editor.update_settings("Background", cx, move |s| s.background = Background::Blur { blur_intensity: intensity }))
        })));
    }
    // One-click connection for Claude Code (MCP).
    let enabled = crate::mcp::McpSettings::load().enabled && crate::mcp::running_port().is_some();
    let mut claude = section("Claude Code", window)
        .child(muted_text("Let Claude Code use this editor over MCP: read the project, import media, edit, render frames and export.", window))
        .child(
            div()
                .flex()
                .gap(px(4.))
                .child(primary_button("connect-claude", if enabled { "Reconnect Claude Code" } else { "Connect to Claude Code" }, window).on_click(cx.listener(|this, _, _, cx| this.connect_claude_code(cx))))
                .when(enabled, |d| d.child(button("disconnect-claude", "Disconnect", window).on_click(cx.listener(|this, _, _, cx| this.disconnect_claude_code(cx))))),
        );
    if let Some((message, error)) = this.mcp_message.clone() {
        let colors = window.theme().colors;
        claude = claude.child(div().text_xs().text_color(if error { colors.destructive } else { colors.foreground }).child(message));
    }
    let scene_name = this.editor.read(cx).project.scene().name.clone();
    let scene_field = this.text_field("scene-name", &scene_name, "Scene name", window, cx, |this, value, _, cx| {
        this.editor.update(cx, |editor, cx| editor.rename_scene(&value, cx));
    });
    div()
        .flex()
        .flex_col()
        .child(claude)
        .child(section("Current scene", window).child(scene_field))
        .child(section("Canvas", window).child(presets).child(row("Custom", window).child(div().w(px(70.)).child(width)).child("×").child(div().w(px(70.)).child(height))))
        .child(section("Frame rate", window).child(fps))
        .child(section("Background colour", window).child(swatches).child(hex))
        .child(section("Gradients", window).child(gradients))
        .child(section("Blur (blurred copy of the main track)", window).child(blurs))
        .into_any_element()
}

fn shortcuts(window: &mut Window) -> AnyElement {
    let entries = [
        ("Space / K", "Play / pause"),
        ("J / L", "Seek back / forward 1s"),
        ("← / →", "Previous / next frame"),
        ("Shift+← / →", "Jump 5s"),
        ("Home / Enter, End", "Go to start, end"),
        ("V / C", "Selection tool / razor tool"),
        ("Alt+click", "Select one side of a linked clip"),
        ("Ctrl+L", "Link / unlink selected clips"),
        ("S", "Split at playhead"),
        ("Q / W", "Split and remove left / right"),
        ("Delete / Backspace", "Delete selection"),
        ("Ctrl+C / Ctrl+V", "Copy / paste at playhead"),
        ("Ctrl+D", "Duplicate"),
        ("Ctrl+A / Esc", "Select all / deselect"),
        ("N", "Toggle snapping"),
        ("B", "Toggle bookmark"),
        ("Ctrl+Z / Ctrl+Shift+Z, Ctrl+Y", "Undo / redo"),
        ("Ctrl+S / Ctrl+Shift+S", "Save / save as"),
        ("Ctrl+O / Ctrl+N", "Open / new project"),
        ("Ctrl+I", "Import media"),
        ("Ctrl+E", "Export"),
        ("Ctrl+wheel, Ctrl+= / Ctrl+-", "Zoom timeline"),
    ];
    let colors = window.theme().colors;
    div()
        .p(px(14.))
        .flex()
        .flex_col()
        .gap(px(4.))
        .children(entries.iter().map(|(keys, what)| {
            div().flex().text_xs().child(div().w(px(200.)).font_family("monospace").text_color(colors.muted_foreground).child(*keys)).child(*what)
        }))
        .into_any_element()
}

#[allow(dead_code)]
fn close(this: &mut Workspace, cx: &mut Context<Workspace>) {
    this.dialog = None;
    cx.notify();
}

#[allow(dead_code)]
pub(super) fn is_open(this: &Workspace) -> bool {
    matches!(this.dialog, Some(Dialog::Export))
}
