//! Projects on disk (`services/storage/`, `core/managers/project-manager.ts`,
//! `save-manager.ts`). A project is one JSON file in the web editor's
//! `TProject` shape plus the media list. Media inside the project's folder
//! is stored relative to it so the folder can move.

use std::path::{Path, PathBuf};

use editor::Project;
use serde::{Deserialize, Serialize};

pub(crate) const EXTENSION: &str = "opencut";

pub(crate) fn data_dir() -> PathBuf {
    let base = std::env::var_os("OPENCUT_DATA_DIR")
        .map(PathBuf::from)
        .or_else(|| dirs::data_dir().map(|dir| dir.join("opencut")))
        .unwrap_or_else(|| PathBuf::from(".opencut"));
    let _ = std::fs::create_dir_all(&base);
    base
}

pub(crate) fn default_project_path(project: &Project) -> PathBuf {
    let dir = data_dir().join("projects");
    let _ = std::fs::create_dir_all(&dir);
    let slug: String = project
        .metadata
        .name
        .chars()
        .map(|c| if c.is_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
        .collect();
    dir.join(format!("{}-{}.{EXTENSION}", slug.trim_matches('-'), &project.metadata.id[..8]))
}

/// Writes the project, making media paths inside its folder relative.
pub(crate) fn save(project: &Project, path: &Path) -> Result<(), String> {
    let mut project = project.clone();
    let dir = path.parent().map(Path::to_path_buf);
    for asset in &mut project.media {
        let absolute = PathBuf::from(&asset.path);
        if let Some(dir) = &dir
            && absolute.is_absolute()
            && let Ok(relative) = absolute.strip_prefix(dir)
        {
            asset.path = relative.to_string_lossy().into_owned();
        }
    }
    project.touch();
    let json = serde_json::to_string_pretty(&project).map_err(|e| e.to_string())?;
    if let Some(dir) = &dir {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    // Write beside and rename, so a crash never leaves half a project.
    let temp = path.with_extension("opencut.tmp");
    std::fs::write(&temp, json).map_err(|e| e.to_string())?;
    std::fs::rename(&temp, path).map_err(|e| e.to_string())?;
    add_recent(path, &project.metadata.name);
    Ok(())
}

/// Reads a project and resolves its media paths to absolute ones.
pub(crate) fn load(path: &Path) -> Result<Project, String> {
    let json = std::fs::read_to_string(path).map_err(|e| format!("can't read {}: {e}", path.display()))?;
    let mut project: Project = serde_json::from_str(&json).map_err(|e| format!("{} isn't an OpenCut project: {e}", path.display()))?;
    let dir = path.parent().map(Path::to_path_buf);
    for asset in &mut project.media {
        let stored = PathBuf::from(&asset.path);
        if !stored.is_absolute()
            && let Some(dir) = &dir
        {
            asset.path = dir.join(stored).to_string_lossy().into_owned();
        }
    }
    if project.scenes.is_empty() {
        return Err("the project has no scenes".into());
    }
    if !project.scenes.iter().any(|scene| scene.id == project.current_scene_id) {
        project.current_scene_id = project.scenes[0].id.clone();
    }
    add_recent(path, &project.metadata.name);
    Ok(project)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(crate) struct RecentProject {
    pub path: PathBuf,
    pub name: String,
}

fn recent_file() -> PathBuf {
    data_dir().join("recent.json")
}

pub(crate) fn recent_projects() -> Vec<RecentProject> {
    std::fs::read_to_string(recent_file())
        .ok()
        .and_then(|json| serde_json::from_str::<Vec<RecentProject>>(&json).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|recent| recent.path.exists())
        .collect()
}

fn add_recent(path: &Path, name: &str) {
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let mut recents = recent_projects();
    recents.retain(|recent| recent.path != path);
    recents.insert(0, RecentProject { path, name: name.to_string() });
    recents.truncate(20);
    if let Ok(json) = serde_json::to_string_pretty(&recents) {
        let _ = std::fs::write(recent_file(), json);
    }
}

pub(crate) fn remove_recent(path: &Path) {
    let mut recents = recent_projects();
    recents.retain(|recent| recent.path != path);
    if let Ok(json) = serde_json::to_string_pretty(&recents) {
        let _ = std::fs::write(recent_file(), json);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use editor::{MediaAsset, MediaType};

    #[test]
    fn save_and_load_round_trip_with_relative_media() {
        let dir = std::env::temp_dir().join(format!("opencut-storage-{}", std::process::id()));
        // SAFETY: tests in this module don't run other threads that read the env.
        unsafe { std::env::set_var("OPENCUT_DATA_DIR", dir.join("data")) };
        std::fs::create_dir_all(dir.join("media")).unwrap();
        let media = dir.join("media/clip.mp4");
        std::fs::write(&media, b"x").unwrap();
        let mut project = Project::new("Round trip");
        project.media.push(MediaAsset {
            id: "m".into(),
            name: "clip.mp4".into(),
            media_type: MediaType::Video,
            path: media.to_string_lossy().into(),
            width: Some(1),
            height: Some(1),
            duration: None,
            fps: None,
            has_audio: false,
            animated: false,
        });
        let path = dir.join("project.opencut");
        save(&project, &path).unwrap();
        let json = std::fs::read_to_string(&path).unwrap();
        assert!(json.contains("\"path\": \"media/clip.mp4\""), "{json}");
        let loaded = load(&path).unwrap();
        assert_eq!(loaded.media[0].path, media.to_string_lossy());
        assert_eq!(loaded.scenes, project.scenes);
        assert_eq!(recent_projects()[0].name, "Round trip");
    }
}
