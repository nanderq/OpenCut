//! Undo / redo (`apps/web/src/commands/`, `core/managers/commands.ts`).
//!
//! The web editor's commands each save the scene's tracks before they run
//! and restore them on undo. Here every edit snapshots the whole project
//! (scenes, settings, media) the same way, which keeps every operation
//! undoable without a per-command inverse.

use crate::model::Project;

const MAX_HISTORY: usize = 200;

#[derive(Debug, Clone)]
struct Entry {
    label: String,
    project: Project,
}

#[derive(Debug, Default, Clone)]
pub struct History {
    undo: Vec<Entry>,
    redo: Vec<Entry>,
}

impl History {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records `before` (the state prior to an edit) so it can be undone.
    pub fn record(&mut self, label: impl Into<String>, before: Project) {
        self.undo.push(Entry { label: label.into(), project: before });
        if self.undo.len() > MAX_HISTORY {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|entry| entry.label.as_str())
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|entry| entry.label.as_str())
    }

    /// Swaps `current` for the previous state. Returns the undone label.
    pub fn undo(&mut self, current: &mut Project) -> Option<String> {
        let entry = self.undo.pop()?;
        let previous = std::mem::replace(current, entry.project);
        self.redo.push(Entry { label: entry.label.clone(), project: previous });
        Some(entry.label)
    }

    pub fn redo(&mut self, current: &mut Project) -> Option<String> {
        let entry = self.redo.pop()?;
        let next = std::mem::replace(current, entry.project);
        self.undo.push(Entry { label: entry.label.clone(), project: next });
        Some(entry.label)
    }

    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_redo_round_trip() {
        let mut project = Project::new("a");
        let mut history = History::new();
        history.record("rename", project.clone());
        project.metadata.name = "b".into();
        assert_eq!(history.undo(&mut project).as_deref(), Some("rename"));
        assert_eq!(project.metadata.name, "a");
        history.redo(&mut project);
        assert_eq!(project.metadata.name, "b");
        history.record("other", project.clone());
        assert!(!history.can_redo());
    }
}
