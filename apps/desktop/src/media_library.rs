//! Media library logic without UI: which files an import picks up, and how
//! the library is filtered and sorted (`assets-panel-store.tsx`,
//! `views/assets.tsx`).

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use editor::{MediaAsset, MediaType};
use serde::{Deserialize, Serialize};

/// Extensions picked up when walking a folder. Files named directly are
/// always tried, since probing sniffs the content.
const MEDIA_EXTENSIONS: &[&str] = &[
    // Video
    "mp4", "m4v", "mov", "mkv", "webm", "avi", "wmv", "flv", "mpg", "mpeg", "m2ts", "mts", "ts", "3gp", "ogv", "mxf",
    // Audio
    "mp3", "wav", "aac", "m4a", "flac", "ogg", "oga", "opus", "aif", "aiff", "wma", "alac",
    // Images
    "png", "jpg", "jpeg", "webp", "gif", "bmp", "apng", "tif", "tiff",
];

const SUBTITLE_EXTENSIONS: &[&str] = &["srt", "ass", "ssa"];

/// Folders deeper than this aren't walked, which also stops symlink loops.
const MAX_DEPTH: usize = 8;

fn extension(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

pub(crate) fn is_subtitle(path: &Path) -> bool {
    SUBTITLE_EXTENSIONS.contains(&extension(path).as_str())
}

fn is_media(path: &Path) -> bool {
    MEDIA_EXTENSIONS.contains(&extension(path).as_str())
}

fn is_hidden(path: &Path) -> bool {
    path.file_name().is_some_and(|name| name.to_string_lossy().starts_with('.'))
}

/// What an import of some paths amounts to.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct ImportPlan {
    /// Media to probe, in order, without duplicates.
    pub media: Vec<PathBuf>,
    pub subtitles: Vec<PathBuf>,
    /// Media already in the library: (path, existing asset id).
    pub already_imported: Vec<(PathBuf, String)>,
}

/// Expands folders (recursively, skipping hidden entries and files that
/// aren't media), drops project files, and leaves out media that's already
/// in the library or named twice.
pub(crate) fn plan_import(paths: Vec<PathBuf>, existing: &[MediaAsset], project_extension: &str) -> ImportPlan {
    let known: HashMap<PathBuf, String> = existing.iter().map(|asset| (canonical(Path::new(&asset.path)), asset.id.clone())).collect();
    let mut seen = HashSet::new();
    let mut plan = ImportPlan::default();
    let mut files = Vec::new();
    for path in paths {
        if path.is_dir() {
            walk(&path, 0, &mut files);
        } else {
            files.push(path);
        }
    }
    for path in files {
        if extension(&path) == project_extension {
            continue;
        }
        if is_subtitle(&path) {
            plan.subtitles.push(path);
            continue;
        }
        let key = canonical(&path);
        if let Some(id) = known.get(&key) {
            plan.already_imported.push((path, id.clone()));
        } else if seen.insert(key) {
            plan.media.push(path);
        }
    }
    plan
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > MAX_DEPTH {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<PathBuf> = entries.filter_map(|entry| entry.ok().map(|e| e.path())).filter(|path| !is_hidden(path)).collect();
    entries.sort_by(|a, b| natural_cmp(&a.to_string_lossy(), &b.to_string_lossy()));
    for path in entries {
        if path.is_dir() {
            walk(&path, depth + 1, out);
        } else if is_media(&path) || is_subtitle(&path) {
            out.push(path);
        }
    }
}

fn canonical(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum SortKey {
    /// Import order.
    #[default]
    Added,
    Name,
    Type,
    Duration,
    Size,
}

impl SortKey {
    pub const ALL: [SortKey; 5] = [SortKey::Added, SortKey::Name, SortKey::Type, SortKey::Duration, SortKey::Size];

    pub fn label(self) -> &'static str {
        match self {
            SortKey::Added => "Date added",
            SortKey::Name => "Name",
            SortKey::Type => "Type",
            SortKey::Duration => "Duration",
            SortKey::Size => "File size",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum TypeFilter {
    #[default]
    All,
    Video,
    Audio,
    Image,
}

impl TypeFilter {
    pub const ALL: [TypeFilter; 4] = [TypeFilter::All, TypeFilter::Video, TypeFilter::Audio, TypeFilter::Image];

    pub fn label(self) -> &'static str {
        match self {
            TypeFilter::All => "All",
            TypeFilter::Video => "Video",
            TypeFilter::Audio => "Audio",
            TypeFilter::Image => "Images",
        }
    }

    pub fn matches(self, asset: &MediaAsset) -> bool {
        match self {
            TypeFilter::All => true,
            TypeFilter::Video => asset.media_type == MediaType::Video,
            TypeFilter::Audio => asset.media_type == MediaType::Audio,
            TypeFilter::Image => asset.media_type == MediaType::Image,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ViewMode {
    #[default]
    List,
    Grid,
}

/// How the library is shown; kept between runs like the web's persisted
/// assets-panel store.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct LibraryView {
    pub sort: SortKey,
    pub descending: bool,
    pub filter: TypeFilter,
    pub mode: ViewMode,
    #[serde(skip)]
    pub query: String,
}

impl Default for LibraryView {
    fn default() -> Self {
        Self { sort: SortKey::Added, descending: false, filter: TypeFilter::All, mode: ViewMode::List, query: String::new() }
    }
}

impl LibraryView {
    fn file() -> PathBuf {
        crate::storage::data_dir().join("media-library.json")
    }

    pub fn load() -> Self {
        std::fs::read_to_string(Self::file()).ok().and_then(|json| serde_json::from_str(&json).ok()).unwrap_or_default()
    }

    pub fn save(&self) {
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(Self::file(), json);
        }
    }

    /// Picks a sort key; picking the current one flips the order.
    pub fn sort_by(&mut self, key: SortKey) {
        if self.sort == key {
            self.descending = !self.descending;
        } else {
            self.sort = key;
            self.descending = false;
        }
    }

    /// Indices into `media` of the assets to show, in display order.
    /// `sizes` holds file sizes in bytes where known.
    pub fn apply(&self, media: &[MediaAsset], sizes: &HashMap<String, u64>) -> Vec<usize> {
        let query = self.query.trim().to_lowercase();
        let mut shown: Vec<usize> = (0..media.len())
            .filter(|&i| self.filter.matches(&media[i]) && (query.is_empty() || media[i].name.to_lowercase().contains(&query)))
            .collect();
        let duration = |asset: &MediaAsset| asset.duration.map_or(0.0, |d| d.to_seconds_f64());
        let type_rank = |asset: &MediaAsset| match asset.media_type {
            MediaType::Video => 0,
            MediaType::Image => 1,
            MediaType::Audio => 2,
        };
        shown.sort_by(|&a, &b| {
            let (x, y) = (&media[a], &media[b]);
            let primary = match self.sort {
                SortKey::Added => a.cmp(&b),
                SortKey::Name => natural_cmp(&x.name, &y.name),
                SortKey::Type => type_rank(x).cmp(&type_rank(y)),
                SortKey::Duration => duration(x).total_cmp(&duration(y)),
                SortKey::Size => sizes.get(&x.id).copied().unwrap_or(0).cmp(&sizes.get(&y.id).copied().unwrap_or(0)),
            };
            let primary = if self.descending { primary.reverse() } else { primary };
            // Ties fall back to name, then import order, so the list never jumps.
            primary.then_with(|| natural_cmp(&x.name, &y.name)).then_with(|| a.cmp(&b))
        });
        shown
    }
}

/// Case-insensitive comparison that orders digit runs by value, so
/// "clip 2" comes before "clip 10".
pub(crate) fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let take = |chars: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut digits = String::new();
                    while let Some(c) = chars.peek().copied().filter(char::is_ascii_digit) {
                        digits.push(c);
                        chars.next();
                    }
                    digits
                };
                let (x, y) = (take(&mut a), take(&mut b));
                let (tx, ty) = (x.trim_start_matches('0'), y.trim_start_matches('0'));
                let ordering = tx.len().cmp(&ty.len()).then_with(|| tx.cmp(ty)).then_with(|| x.len().cmp(&y.len()));
                if ordering != Ordering::Equal {
                    return ordering;
                }
            }
            (Some(x), Some(y)) => {
                let ordering = x.to_lowercase().cmp(y.to_lowercase());
                if ordering != Ordering::Equal {
                    return ordering;
                }
                a.next();
                b.next();
            }
        }
    }
}

/// "1.2 MB" style sizes.
pub(crate) fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 { format!("{bytes} B") } else { format!("{value:.1} {}", UNITS[unit]) }
}

/// "4.2s" under a minute, then "1:07" / "1:02:05".
pub(crate) fn format_duration(seconds: f64) -> String {
    if seconds < 59.95 {
        return format!("{:.1}s", seconds.max(0.0));
    }
    let whole = seconds.round().max(0.0) as u64;
    let (h, m, s) = (whole / 3600, (whole / 60) % 60, whole % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(id: &str, name: &str, media_type: MediaType, seconds: Option<f64>) -> MediaAsset {
        MediaAsset {
            id: id.into(),
            name: name.into(),
            media_type,
            path: format!("/nowhere/{name}"),
            width: None,
            height: None,
            duration: seconds.map(editor::secs),
            fps: None,
            has_audio: false,
            animated: false,
        }
    }

    fn names(media: &[MediaAsset], order: &[usize]) -> Vec<String> {
        order.iter().map(|&i| media[i].name.clone()).collect()
    }

    #[test]
    fn natural_order() {
        let mut names = vec!["clip 10.mp4", "Clip 2.mp4", "clip 1.mp4", "b.png", "A.png", "clip 02.mp4"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(names, ["A.png", "b.png", "clip 1.mp4", "Clip 2.mp4", "clip 02.mp4", "clip 10.mp4"]);
    }

    #[test]
    fn sorts_filters_and_searches() {
        let media = vec![
            asset("1", "song.mp3", MediaType::Audio, Some(180.0)),
            asset("2", "shot 10.mp4", MediaType::Video, Some(4.0)),
            asset("3", "logo.png", MediaType::Image, None),
            asset("4", "shot 2.mp4", MediaType::Video, Some(12.0)),
        ];
        let sizes = HashMap::from([("1".to_string(), 5_000), ("2".to_string(), 90_000), ("3".to_string(), 100), ("4".to_string(), 40_000)]);
        let mut view = LibraryView::default();
        assert_eq!(names(&media, &view.apply(&media, &sizes)), ["song.mp3", "shot 10.mp4", "logo.png", "shot 2.mp4"]);

        view.sort_by(SortKey::Name);
        assert_eq!(names(&media, &view.apply(&media, &sizes)), ["logo.png", "shot 2.mp4", "shot 10.mp4", "song.mp3"]);
        view.sort_by(SortKey::Name);
        assert!(view.descending);
        assert_eq!(names(&media, &view.apply(&media, &sizes)), ["song.mp3", "shot 10.mp4", "shot 2.mp4", "logo.png"]);

        view.sort_by(SortKey::Duration);
        assert!(!view.descending);
        assert_eq!(names(&media, &view.apply(&media, &sizes)), ["logo.png", "shot 10.mp4", "shot 2.mp4", "song.mp3"]);

        view.sort_by(SortKey::Size);
        assert_eq!(names(&media, &view.apply(&media, &sizes)), ["logo.png", "song.mp3", "shot 2.mp4", "shot 10.mp4"]);

        view.sort_by(SortKey::Type);
        assert_eq!(names(&media, &view.apply(&media, &sizes)), ["shot 2.mp4", "shot 10.mp4", "logo.png", "song.mp3"]);

        view.filter = TypeFilter::Video;
        view.query = "10".into();
        assert_eq!(names(&media, &view.apply(&media, &sizes)), ["shot 10.mp4"]);
    }

    #[test]
    fn import_walks_folders_and_skips_duplicates() {
        let dir = std::env::temp_dir().join(format!("opencut-library-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("shoot/day 2")).unwrap();
        std::fs::create_dir_all(dir.join(".cache")).unwrap();
        for file in ["shoot/clip 10.mp4", "shoot/clip 2.mov", "shoot/notes.txt", "shoot/.hidden.mp4", "shoot/day 2/a.wav", "shoot/subs.srt", ".cache/x.mp4", "loose.bin", "old.opencut"] {
            std::fs::write(dir.join(file), b"x").unwrap();
        }
        let existing = vec![MediaAsset { path: dir.join("shoot/clip 2.mov").to_string_lossy().into(), ..asset("known", "clip 2.mov", MediaType::Video, None) }];
        let plan = plan_import(
            vec![dir.join("shoot"), dir.join("loose.bin"), dir.join("shoot/clip 10.mp4"), dir.join("old.opencut")],
            &existing,
            "opencut",
        );
        let relative = |paths: &[PathBuf]| paths.iter().map(|p| p.strip_prefix(&dir).unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>();
        // Files named directly are tried whatever their extension; a file named twice is imported once.
        assert_eq!(relative(&plan.media), ["shoot/clip 10.mp4", "shoot/day 2/a.wav", "loose.bin"]);
        assert_eq!(relative(&plan.subtitles), ["shoot/subs.srt"]);
        assert_eq!(plan.already_imported.len(), 1);
        assert_eq!(plan.already_imported[0].1, "known");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn formats() {
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(1_234_567), "1.2 MB");
        assert_eq!(format_duration(0.26), "0.3s");
        assert_eq!(format_duration(7.4), "7.4s");
        assert_eq!(format_duration(67.0), "1:07");
        assert_eq!(format_duration(3725.0), "1:02:05");
    }
}
