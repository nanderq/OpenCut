//! Draws the whole window offscreen, to check what gets redrawn and time it:
//! `cargo test --release -p opencut-desktop draw_times -- --ignored --nocapture`.

use std::time::Instant;

use editor::timeline::{Placement, insert_element};
use editor::{Element, ElementKind, MediaAsset, MediaType, Project, VideoData, Visual, secs};
use gpui::{Entity, TestAppContext, VisualTestContext, px, size};

use super::panels::PanelKind;
use super::{EditMode, Workspace};

fn project(clips: usize) -> Project {
    let mut project = Project::new("draw");
    for index in 0..40 {
        project.media.push(MediaAsset {
            id: format!("m{index}"),
            name: format!("clip {index}.mp4"),
            media_type: MediaType::Video,
            path: "/nonexistent.mp4".into(),
            width: Some(1920),
            height: Some(1080),
            duration: Some(secs(60.0)),
            fps: Some(30.0),
            has_audio: false,
            animated: false,
        });
    }
    let track = project.tracks().main.id.clone();
    for index in 0..clips {
        let kind = ElementKind::Video(VideoData { media_id: format!("m{}", index % 40), volume: None, muted: None, is_source_audio_enabled: None, retime: None, visual: Visual::default() });
        insert_element(project.tracks_mut(), Element::new(format!("clip {index}"), secs(index as f64 * 0.05), secs(0.05), kind), Placement::Track(track.clone()));
    }
    project
}

fn open(clips: usize, cx: &mut TestAppContext) -> (Entity<Workspace>, &mut VisualTestContext) {
    // Safety: every test here sets the same values, before starting the app.
    unsafe {
        std::env::set_var("OPENCUT_NO_PREVIEW", "1");
        std::env::set_var("OPENCUT_DATA_DIR", std::env::temp_dir().join("opencut-draw-tests"));
    }
    cx.update(super::bind_keys);
    let editor = cx.update(|cx| crate::state::new_project_entity(project(clips), None, cx));
    let (workspace, cx) = cx.add_window_view(|window, cx| {
        let mut workspace = Workspace::new(editor, window, cx);
        workspace.mode = EditMode::Advanced;
        workspace
    });
    cx.simulate_resize(size(px(1600.), px(1000.)));
    cx.run_until_parked();
    let editor = workspace.read_with(cx, |w, _| w.editor.clone());
    cx.update(|_, cx| editor.update(cx, |e, cx| {
        let first = e.tracks().main.elements[0].id.clone();
        let track = e.tracks().main.id.clone();
        e.selection = vec![editor::timeline::ElementRef::new(&track, &first)];
        cx.notify();
    }));
    (workspace, cx)
}

#[gpui::test]
#[ignore = "a benchmark"]
fn draw_times(cx: &mut TestAppContext) {
    for clips in [1, 300] {
        let (workspace, cx) = open(clips, cx);
        let editor = workspace.read_with(cx, |w, _| w.editor.clone());
        let frames = 200;
        let start = Instant::now();
        for i in 0..frames {
            cx.update(|_, cx| editor.update(cx, |e, cx| {
                e.playhead = secs(i as f64 / 30.0);
                cx.emit(crate::state::EditorEvent::PlayheadMoved);
            }));
        }
        let playing = start.elapsed().as_secs_f64() * 1000.0 / frames as f64;
        let start = Instant::now();
        for _ in 0..frames {
            cx.update(|_, cx| workspace.update(cx, |_, cx| cx.notify()));
        }
        let all = start.elapsed().as_secs_f64() * 1000.0 / frames as f64;
        println!("{clips} clips: {playing:.2} ms to draw a playback frame, {all:.2} ms to draw everything");
    }
}

/// How often each panel is drawn while `change` happens once.
fn drawn(workspace: &Entity<Workspace>, cx: &mut VisualTestContext, change: impl FnOnce(&mut crate::state::Editor, &mut gpui::Context<crate::state::Editor>)) -> Vec<PanelKind> {
    use PanelKind::*;
    let kinds = [Header, Assets, Preview, Inspector, Timeline, Playhead];
    let count = |cx: &mut VisualTestContext| workspace.read_with(cx, |w, cx| kinds.map(|kind| w.panels.get(kind).read(cx).draws));
    cx.run_until_parked();
    let before = count(cx);
    let editor = workspace.read_with(cx, |w, _| w.editor.clone());
    cx.update(|_, cx| editor.update(cx, change));
    cx.run_until_parked();
    let after = count(cx);
    kinds.into_iter().enumerate().filter(|(i, _)| after[*i] > before[*i]).map(|(_, kind)| kind).collect()
}

#[gpui::test]
fn redraws_only_what_changed(cx: &mut TestAppContext) {
    use PanelKind::*;
    let (workspace, cx) = open(5, cx);
    assert_eq!(drawn(&workspace, cx, |e, cx| e.seek(secs(0.1), cx)), [Preview, Playhead]);
    assert_eq!(drawn(&workspace, cx, |e, cx| e.set_zoom(2.0, cx)), [Timeline, Playhead]);
    assert_eq!(drawn(&workspace, cx, |_, _| {}), []);
    // Edits show everywhere.
    assert_eq!(drawn(&workspace, cx, |e, cx| e.select_all(cx)), [Header, Assets, Preview, Inspector, Timeline, Playhead]);
    // An animated selection changes with the playhead.
    drawn(&workspace, cx, |e, cx| {
        let r = e.selection[0].clone();
        e.selection = vec![r.clone()];
        e.toggle_keyframe(&r, editor::animation::OPACITY, cx);
    });
    assert_eq!(drawn(&workspace, cx, |e, cx| e.seek(secs(0.2), cx)), [Preview, Inspector, Playhead]);
}

#[gpui::test]
fn panels_fill_the_window(cx: &mut TestAppContext) {
    let (workspace, cx) = open(5, cx);
    let (content, preview) = workspace.read_with(cx, |w, _| (w.timeline.content.get().unwrap(), w.preview.area.get().unwrap()));
    // 1600x1000, less 6px gutters, the 150px track headers and side panels.
    assert_eq!(content.size.width, px(1600. - 12. - 150.));
    assert_eq!(content.bottom(), px(1000. - 6.));
    assert_eq!(preview.size.width, px(1600. - 24. - 300. - 320. - 20.));
}
