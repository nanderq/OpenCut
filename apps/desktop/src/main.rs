//! OpenCut desktop: a video editor built with GPUI.
//!
//! `opencut-desktop [project.opencut | media files…]` opens a project, or
//! starts a new one importing the given media.

use std::path::PathBuf;

use gpui::{App, AppContext, Application, Bounds, SharedString, TitlebarOptions, WindowBounds, WindowOptions, px, size};

mod components;
mod mcp;
mod media_library;
mod playback;
mod preview_worker;
mod state;
mod storage;
mod theme;
mod ui;

fn main() {
    #[cfg(target_os = "linux")]
    {
        let is_wsl = std::fs::read_to_string("/proc/sys/kernel/osrelease")
            .is_ok_and(|release| release.to_ascii_lowercase().contains("microsoft"));
        let x11_configured = std::env::var_os("DISPLAY").is_some_and(|display| !display.is_empty());
        let wayland_configured = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|display| !display.is_empty());

        if is_wsl && x11_configured && wayland_configured {
            // GPUI 0.2.2 requires xdg_wm_base v2+, while current WSLg advertises v1 and panics.
            // Safety: this is the first statement in `main`, before GPUI or anything
            // else has spawned a thread. No other thread exists yet, so keep this
            // block first if anything is added above it.
            unsafe {
                std::env::remove_var("WAYLAND_DISPLAY");
            }
        }
    }

    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info,naga=warn,blade_graphics=warn,wgpu_core=warn,wgpu_hal=warn")).init();
    media::init();

    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let project_arg = args.iter().find(|p| p.extension().is_some_and(|e| e == storage::EXTENSION)).cloned();
    let media_args: Vec<PathBuf> = args.iter().filter(|p| p.extension().is_none_or(|e| e != storage::EXTENSION)).cloned().collect();

    Application::new().with_assets(ui::icons::Assets).run(move |cx: &mut App| {
        ui::bind_keys(cx);
        let bounds = Bounds::centered(None, size(px(1600.), px(1000.)), cx);
        cx.open_window(
            WindowOptions {
                titlebar: Some(TitlebarOptions { title: Some(SharedString::from("OpenCut")), ..Default::default() }),
                window_bounds: Some(WindowBounds::Maximized(bounds)),
                app_id: Some("opencut".into()),
                ..Default::default()
            },
            move |window, cx| {
                let (project, path) = match project_arg.as_ref().map(|p| (storage::load(p), p.clone())) {
                    Some((Ok(project), path)) => (project, Some(path)),
                    Some((Err(error), _)) => {
                        log::error!("{error}");
                        (editor::Project::new("Untitled"), None)
                    }
                    None => (editor::Project::new(format!("Project {}", storage::recent_projects().len() + 1)), None),
                };
                let editor = state::new_project_entity(project, path, cx);
                if !media_args.is_empty() {
                    let media = media_args.clone();
                    editor.update(cx, |editor, cx| editor.import_paths(media, cx));
                }
                cx.new(|cx| {
                    cx.observe_window_appearance(window, |_, window, _| window.refresh()).detach();
                    ui::Workspace::new(editor, window, cx)
                })
            },
        )
        .expect("failed to open the main window");
        cx.activate(true);
    });
}
