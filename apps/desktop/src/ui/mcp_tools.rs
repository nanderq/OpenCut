//! Runs MCP tool calls (see `crate::mcp`) against the open editor, on the
//! UI thread, through the same edit operations the UI uses (so every change
//! is undoable and autosaved).

use std::path::PathBuf;

use editor::animation::{self, AnimValue};
use editor::timeline::{self, Edge, ElementRef, Placement, RetainSide};
use editor::*;
use gpui::Context;
use serde_json::{Value, json};

use super::Workspace;
use crate::mcp::ToolCall;
use crate::state::{Editor, ExportStatus};

type Reply = std::sync::mpsc::Sender<Result<Vec<Value>, String>>;

fn text(value: impl Into<String>) -> Vec<Value> {
    vec![json!({"type": "text", "text": value.into()})]
}

fn json_text(value: Value) -> Vec<Value> {
    text(serde_json::to_string_pretty(&value).unwrap_or_default())
}

fn arg_f64(args: &Value, key: &str) -> Option<f64> {
    args.get(key).and_then(Value::as_f64)
}

fn arg_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

fn require_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    arg_str(args, key).ok_or_else(|| format!("missing \"{key}\""))
}

fn find(editor: &Editor, element_id: &str) -> Result<ElementRef, String> {
    editor
        .tracks()
        .find_element(element_id)
        .map(|(track, element)| ElementRef::new(&track.id, &element.id))
        .ok_or_else(|| format!("no element with id {element_id}"))
}

fn summary(editor: &Editor) -> Value {
    let project = &editor.project;
    let tracks: Vec<Value> = project
        .tracks()
        .ordered()
        .enumerate()
        .map(|(index, track)| {
            json!({
                "index": index,
                "id": track.id,
                "type": track.track_type,
                "name": track.name,
                "main": project.tracks().is_main(&track.id),
                "muted": track.is_muted(),
                "hidden": track.is_hidden(),
                "elements": track.elements.iter().map(|e| {
                    let mut value = json!({
                        "id": e.id,
                        "name": e.name,
                        "type": e.element_type(),
                        "start": e.start_time.to_seconds_f64(),
                        "end": e.end_time().to_seconds_f64(),
                        "duration": e.duration.to_seconds_f64(),
                        "trimStart": e.trim_start.to_seconds_f64(),
                        "trimEnd": e.trim_end.to_seconds_f64(),
                        "hidden": e.is_hidden(),
                    });
                    if let Some(media) = e.media_id() { value["mediaId"] = json!(media); }
                    if let Some(visual) = e.visual() {
                        value["transform"] = json!({"x": visual.transform.position.x, "y": visual.transform.position.y, "scaleX": visual.transform.scale_x, "scaleY": visual.transform.scale_y, "rotation": visual.transform.rotate});
                        value["opacity"] = json!(visual.opacity);
                        value["blendMode"] = json!(visual.blend_mode.unwrap_or_default());
                        value["effects"] = json!(visual.effects.iter().map(|f| &f.effect_type).collect::<Vec<_>>());
                        value["masks"] = json!(visual.masks.iter().map(|m| m.mask_type).collect::<Vec<_>>());
                    }
                    if let Some(volume) = e.volume() { value["volumeDb"] = json!(volume); value["muted"] = json!(e.is_muted()); }
                    if let Some(retime) = e.retime() { value["speed"] = json!(retime.rate); }
                    if let ElementKind::Text(t) = &e.kind { value["content"] = json!(t.content); value["fontSize"] = json!(t.font_size); value["color"] = json!(t.color); }
                    if let Some(animations) = &e.animations { value["animated"] = json!(animations.bindings.keys().collect::<Vec<_>>()); }
                    value
                }).collect::<Vec<_>>(),
                "transitions": track.transitions.iter().map(|t| json!({"id": t.id, "from": t.from_id, "to": t.to_id, "kind": t.kind, "duration": t.duration.to_seconds_f64()})).collect::<Vec<_>>(),
            })
        })
        .collect();
    json!({
        "name": project.metadata.name,
        "file": editor.project_path,
        "canvas": project.settings.canvas_size,
        "fps": project.settings.fps.as_f64(),
        "background": project.settings.background,
        "duration": project.duration().to_seconds_f64(),
        "playhead": editor.playhead.to_seconds_f64(),
        "playing": editor.is_playing(),
        "selection": editor.selection.iter().map(|r| &r.element_id).collect::<Vec<_>>(),
        "media": project.media.iter().map(|m| json!({"id": m.id, "name": m.name, "type": m.media_type, "path": m.path, "width": m.width, "height": m.height, "duration": m.duration.map(|d| d.to_seconds_f64()), "hasAudio": m.has_audio, "animated": m.animated})).collect::<Vec<_>>(),
        "tracks": tracks,
    })
}

/// Handles one call. Most answer at once; slow ones (import, render,
/// export with wait) answer from a task.
pub(crate) fn handle(this: &mut Workspace, call: ToolCall, cx: &mut Context<Workspace>) {
    let ToolCall { name, args, reply } = call;
    let result = match name.as_str() {
        "import_media" => return import(this, &args, reply, cx),
        "render_frame" => return render_frame(this, &args, reply, cx),
        "export" => return export(this, &args, reply, cx),
        _ => this.editor.update(cx, |editor, cx| run(editor, &name, &args, cx)),
    };
    let _ = reply.send(result);
}

fn run(editor: &mut Editor, name: &str, args: &Value, cx: &mut Context<Editor>) -> Result<Vec<Value>, String> {
    match name {
        "get_project" => Ok(json_text(summary(editor))),
        "add_media_to_timeline" => {
            let media_id = require_str(args, "media_id")?;
            let asset = editor.project.media(media_id).cloned().ok_or("no media with that id")?;
            let start = arg_f64(args, "start").map(secs).unwrap_or(editor.playhead);
            let element = editor.element_for_media(&asset, start);
            let track_type = TrackType::for_element(element.element_type());
            let placement = match args.get("track_index").and_then(Value::as_u64).and_then(|i| editor.tracks().track_at(i as usize)) {
                Some(track) if track.track_type == track_type => Placement::Track(track.id.clone()),
                Some(_) => Placement::NewTrackAt(args["track_index"].as_u64().unwrap_or(0) as usize),
                None if asset.media_type != MediaType::Audio && timeline::is_span_free(&editor.tracks().main, element.start_time, element.duration, &Default::default()) => {
                    Placement::Track(editor.tracks().main.id.clone())
                }
                None => Placement::FirstAvailable,
            };
            let r = editor.add_element("Add media", element, placement, cx).ok_or("that track can't take it there (overlap or wrong track type)")?;
            Ok(json_text(json!({"element_id": r.element_id, "track_id": r.track_id})))
        }
        "add_text" => {
            let mut data = TextData { content: require_str(args, "content")?.to_string(), ..TextData::default() };
            if let Some(size) = arg_f64(args, "font_size") {
                data.font_size = size;
            }
            if let Some(color) = arg_str(args, "color") {
                data.color = color.to_string();
            }
            let start = arg_f64(args, "start").map(secs).unwrap_or(editor.playhead);
            let duration = secs(arg_f64(args, "duration").unwrap_or(crate::state::DEFAULT_ELEMENT_SECONDS));
            let element = Element::new("Text", start, duration, ElementKind::Text(data));
            let r = editor.add_element("Add text", element, Placement::FirstAvailable, cx).ok_or("couldn't place the text")?;
            Ok(json_text(json!({"element_id": r.element_id, "track_id": r.track_id})))
        }
        "update_element" => {
            let r = find(editor, require_str(args, "element_id")?)?;
            editor.begin_gesture("Update element");
            let mut changed = Vec::new();
            for (key, path) in [("position_x", animation::POSITION_X), ("position_y", animation::POSITION_Y), ("rotation", animation::ROTATE), ("opacity", animation::OPACITY), ("volume", animation::VOLUME)] {
                if let Some(value) = arg_f64(args, key) {
                    editor.set_property(&r, path, AnimValue::Number(value), cx);
                    changed.push(key);
                }
            }
            if let Some(scale) = arg_f64(args, "scale") {
                editor.set_property(&r, animation::SCALE_X, AnimValue::Number(scale), cx);
                editor.set_property(&r, animation::SCALE_Y, AnimValue::Number(scale), cx);
                changed.push("scale");
            }
            if let Some(color) = arg_str(args, "color") {
                editor.set_property(&r, animation::COLOR, AnimValue::Color(color.into()), cx);
                changed.push("color");
            }
            if let Some(speed) = arg_f64(args, "speed") {
                let pitch = editor.tracks().element(&r.track_id, &r.element_id).is_some_and(|e| retime::maintain_pitch(e.retime()));
                editor.set_speed(&r, speed, pitch, cx);
                changed.push("speed");
            }
            let fields = args.clone();
            editor.update_element(&r, "Update element", cx, |element| {
                if let Some(name) = fields.get("name").and_then(Value::as_str) {
                    element.name = name.into();
                }
                if let Some(start) = fields.get("start").and_then(Value::as_f64) {
                    element.start_time = secs(start.max(0.0));
                }
                if let Some(hidden) = fields.get("hidden").and_then(Value::as_bool) {
                    element.hidden = Some(hidden);
                }
                if let Some(muted) = fields.get("muted").and_then(Value::as_bool) {
                    element.set_muted(muted);
                }
                if let Some(mode) = fields.get("blend_mode").and_then(|v| serde_json::from_value::<BlendMode>(v.clone()).ok())
                    && let Some(visual) = element.visual_mut()
                {
                    visual.blend_mode = Some(mode);
                }
                if let ElementKind::Text(text) = &mut element.kind {
                    if let Some(content) = fields.get("content").and_then(Value::as_str) {
                        text.content = content.into();
                    }
                    if let Some(size) = fields.get("font_size").and_then(Value::as_f64) {
                        text.font_size = size;
                    }
                }
            });
            editor.end_gesture();
            Ok(text(format!("updated {}", r.element_id)))
        }
        "add_keyframe" => {
            let r = find(editor, require_str(args, "element_id")?)?;
            let path = require_str(args, "property")?.to_string();
            let time = secs(arg_f64(args, "time").ok_or("missing \"time\"")?);
            let value = match &args["value"] {
                Value::Number(n) => AnimValue::Number(n.as_f64().unwrap_or(0.0)),
                Value::String(s) => AnimValue::Color(s.clone()),
                _ => return Err("value must be a number or a colour".into()),
            };
            let mut ok = false;
            editor.update_element(&r, "Add keyframe", cx, |element| {
                if animation::supports_property(element, &path) {
                    let local = (time - element.start_time).clamp(MediaTime::ZERO, element.duration);
                    element.animations = animation::upsert_keyframe(element.animations.as_ref(), &path, local, &value, None);
                    ok = true;
                }
            });
            if ok { Ok(text(format!("keyframe on {path}"))) } else { Err(format!("{path} can't be animated on this element")) }
        }
        "trim_element" => {
            let r = find(editor, require_str(args, "element_id")?)?;
            let edge = if require_str(args, "edge")? == "start" { Edge::Start } else { Edge::End };
            editor.trim(&r, edge, secs(arg_f64(args, "time").ok_or("missing \"time\"")?), cx);
            Ok(text("trimmed"))
        }
        "split" => {
            let time = secs(arg_f64(args, "time").ok_or("missing \"time\"")?);
            let refs: Vec<ElementRef> = match args.get("element_ids").and_then(Value::as_array) {
                Some(ids) => ids.iter().filter_map(Value::as_str).filter_map(|id| find(editor, id).ok()).collect(),
                None => timeline::elements_at_time(editor.tracks(), time),
            };
            let mut right = Vec::new();
            editor.edit("Split", cx, |project| {
                right = timeline::split_elements(project.tracks_mut(), &refs, time, RetainSide::Both);
                !right.is_empty()
            });
            Ok(json_text(json!({"new_element_ids": right.iter().map(|r| &r.element_id).collect::<Vec<_>>()})))
        }
        "delete_elements" => {
            let ids = args.get("element_ids").and_then(Value::as_array).ok_or("missing \"element_ids\"")?;
            let refs: Vec<ElementRef> = ids.iter().filter_map(Value::as_str).filter_map(|id| find(editor, id).ok()).collect();
            let ripple = editor.ripple;
            editor.edit("Delete", cx, |project| {
                timeline::delete_elements(project.tracks_mut(), &refs, ripple);
                true
            });
            Ok(text(format!("deleted {}", refs.len())))
        }
        "add_transition" => {
            let r = find(editor, require_str(args, "element_id")?)?;
            let kind = TransitionKind::parse(require_str(args, "kind")?).ok_or("unknown transition kind")?;
            editor.add_transition(&r, kind, arg_f64(args, "duration").unwrap_or(editor::transitions::DEFAULT_DURATION_SECONDS), cx)?;
            Ok(text(format!("added {} after {}", kind.label(), r.element_id)))
        }
        "set_project_settings" => {
            if let Some(name) = arg_str(args, "name") {
                editor.rename_project(name, cx);
            }
            let args = args.clone();
            editor.update_settings("Project settings", cx, move |s| {
                if let (Some(w), Some(h)) = (args.get("width").and_then(Value::as_u64), args.get("height").and_then(Value::as_u64)) {
                    s.canvas_size = CanvasSize { width: (w as u32).clamp(16, 8192), height: (h as u32).clamp(16, 8192) };
                    s.canvas_size_mode = Some(CanvasSizeMode::Custom);
                }
                if let Some(fps) = args.get("fps").and_then(Value::as_u64) {
                    s.fps = FrameRate::new(fps.clamp(1, 240) as u32, 1);
                }
                if let Some(color) = args.get("background_color").and_then(Value::as_str) {
                    s.background = Background::Color { color: color.into() };
                }
                if let Some(blur) = args.get("background_blur").and_then(Value::as_f64) {
                    s.background = Background::Blur { blur_intensity: blur };
                }
            });
            Ok(json_text(json!({"canvas": editor.project.settings.canvas_size, "fps": editor.project.settings.fps.as_f64()})))
        }
        "seek" => {
            editor.seek(secs(arg_f64(args, "time").ok_or("missing \"time\"")?), cx);
            Ok(text(format!("playhead at {:.3}s", editor.playhead.to_seconds_f64())))
        }
        "play" => {
            editor.play(cx);
            Ok(text("playing"))
        }
        "pause" => {
            editor.pause(cx);
            Ok(text(format!("paused at {:.3}s", editor.playhead.to_seconds_f64())))
        }
        "undo" => {
            editor.undo(cx);
            Ok(text("undone"))
        }
        "redo" => {
            editor.redo(cx);
            Ok(text("redone"))
        }
        "save" => {
            editor.save(cx);
            Ok(text(format!("saved {}", editor.project_path.display())))
        }
        "get_export_status" => Ok(json_text(export_status(editor))),
        other => Err(format!("unknown tool {other}")),
    }
}

fn export_status(editor: &Editor) -> Value {
    match &editor.export_status {
        ExportStatus::Idle => json!({"state": "idle"}),
        ExportStatus::Running { progress } => json!({"state": "running", "progress": progress}),
        ExportStatus::Done { path } => json!({"state": "done", "path": path}),
        ExportStatus::Failed { message } => json!({"state": "failed", "error": message}),
        ExportStatus::Cancelled => json!({"state": "cancelled"}),
    }
}

fn import(this: &mut Workspace, args: &Value, reply: Reply, cx: &mut Context<Workspace>) {
    let paths: Vec<PathBuf> = args.get("paths").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(PathBuf::from).collect()).unwrap_or_default();
    if paths.is_empty() {
        let _ = reply.send(Err("missing \"paths\"".into()));
        return;
    }
    let editor = this.editor.clone();
    cx.spawn(async move |_, cx| {
        let mut out = Vec::new();
        for path in paths {
            let extension = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
            if matches!(extension.as_str(), "srt" | "ass" | "ssa") {
                let _ = editor.update(cx, |editor, cx| editor.import_subtitles(&path, cx));
                out.push(json!({"path": path, "imported": "captions"}));
                continue;
            }
            let probe_path = path.clone();
            let probed = cx.background_executor().spawn(async move { media::probe(&probe_path) }).await;
            match probed {
                Ok(info) => {
                    let id = editor.update(cx, |editor, cx| editor.add_asset(path.clone(), info, cx)).ok();
                    out.push(json!({"path": path, "media_id": id}));
                }
                Err(error) => out.push(json!({"path": path, "error": error.to_string()})),
            }
        }
        let _ = reply.send(Ok(json_text(json!(out))));
    })
    .detach();
}

fn render_frame(this: &mut Workspace, args: &Value, reply: Reply, cx: &mut Context<Workspace>) {
    let editor = this.editor.read(cx);
    let project = editor.snapshot.clone();
    let dir = editor.project_dir();
    let time = arg_f64(args, "time").map(secs).unwrap_or(editor.playhead);
    let canvas = project.settings.canvas_size;
    let scale = (960.0 / canvas.width as f64).min(1.0);
    let (w, h) = (((canvas.width as f64 * scale).round() as u32).max(2), ((canvas.height as f64 * scale).round() as u32).max(2));
    std::thread::spawn(move || {
        let result = (|| -> Result<Vec<Value>, String> {
            let mut renderer = engine::Renderer::new(engine::MediaCache::new(dir, Some(1280), Some(2048))).map_err(|e| e.to_string())?;
            let frame = renderer.render(&project, time, w, h).map_err(|e| e.to_string())?;
            let image = image::RgbaImage::from_raw(w, h, frame.to_rgba()).ok_or("bad frame")?;
            let mut png = Vec::new();
            image.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).map_err(|e| e.to_string())?;
            use base64::Engine;
            Ok(vec![
                json!({"type": "image", "data": base64::engine::general_purpose::STANDARD.encode(png), "mimeType": "image/png"}),
                json!({"type": "text", "text": format!("Frame at {:.3}s ({w}x{h})", time.to_seconds_f64())}),
            ])
        })();
        let _ = reply.send(result);
    });
}

fn export(this: &mut Workspace, args: &Value, reply: Reply, cx: &mut Context<Workspace>) {
    let Some(path) = arg_str(args, "path").map(PathBuf::from) else {
        let _ = reply.send(Err("missing \"path\"".into()));
        return;
    };
    let format = match arg_str(args, "format").unwrap_or_else(|| path.extension().and_then(|e| e.to_str()).unwrap_or("mp4")) {
        "webm" => media::encode::ExportFormat::WebM,
        _ => media::encode::ExportFormat::Mp4,
    };
    let quality = match arg_str(args, "quality").unwrap_or("high") {
        "low" => media::encode::Quality::Low,
        "medium" => media::encode::Quality::Medium,
        "very_high" => media::encode::Quality::VeryHigh,
        _ => media::encode::Quality::High,
    };
    let include_audio = args.get("include_audio").and_then(Value::as_bool).unwrap_or(true);
    let wait = args.get("wait").and_then(Value::as_bool).unwrap_or(false);
    let editor = this.editor.clone();
    editor.update(cx, |editor, cx| {
        editor.export_settings.format = format;
        editor.export_settings.quality = quality;
        editor.export_settings.include_audio = include_audio;
        editor.start_export(path.clone(), cx);
    });
    if !wait {
        let _ = reply.send(Ok(text(format!("export started to {}; poll get_export_status", path.display()))));
        return;
    }
    cx.spawn(async move |_, cx| {
        loop {
            cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
            let Ok(status) = editor.read_with(cx, |editor, _| export_status(editor)) else { break };
            if status["state"] != "running" {
                let _ = reply.send(if status["state"] == "done" { Ok(json_text(status)) } else { Err(status.to_string()) });
                break;
            }
        }
    })
    .detach();
}
