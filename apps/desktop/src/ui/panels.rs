//! The window's panels as separate views, so a change redraws only the
//! panels it affects.
//!
//! GPUI redraws a view when it's notified and, for a view used with
//! `cached`, replays its last layout and drawing otherwise. The panels draw
//! from the shared `Workspace`: notifying the workspace or the editor
//! redraws them all, while the frequent changes (playback, scrubbing,
//! scrolling, zooming) come as an `EditorEvent` that names what changed.
//! Hovers and animations notify the panel they're in by themselves.

use gpui::{AnyView, AppContext, Context, Entity, StyleRefinement, WeakEntity, Window, div, prelude::*, px};

use super::{Workspace, assets, header, inspector, preview, timeline};
use crate::state::EditorEvent;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum PanelKind {
    Header,
    Assets,
    Preview,
    Inspector,
    Timeline,
    /// The line over the timeline, on its own because it moves every frame.
    Playhead,
}

pub(crate) struct Panel {
    workspace: WeakEntity<Workspace>,
    kind: PanelKind,
    /// Times drawn, for tests.
    pub draws: usize,
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.draws += 1;
        let kind = self.kind;
        let content = self.workspace.update(cx, |workspace, cx| match kind {
            PanelKind::Header => header::render(workspace, window, cx),
            PanelKind::Assets => assets::render(workspace, window, cx),
            PanelKind::Preview => preview::render(workspace, window, cx),
            PanelKind::Inspector => inspector::render(workspace, window, cx),
            PanelKind::Timeline => timeline::render(workspace, window, cx),
            PanelKind::Playhead => timeline::render_playhead(workspace, window, cx),
        });
        div().size_full().flex().children(content.ok())
    }
}

pub(crate) struct Panels {
    all: [Entity<Panel>; 6],
}

impl Panels {
    pub(crate) fn new(cx: &mut Context<Workspace>) -> Self {
        use PanelKind::*;
        let workspace = cx.weak_entity();
        // In the order of `PanelKind`.
        Self { all: [Header, Assets, Preview, Inspector, Timeline, Playhead].map(|kind| cx.new(|_| Panel { workspace: workspace.clone(), kind, draws: 0 })) }
    }

    pub(crate) fn get(&self, kind: PanelKind) -> &Entity<Panel> {
        &self.all[kind as usize]
    }

    pub(crate) fn redraw(&self, kinds: &[PanelKind], cx: &mut Context<Workspace>) {
        for kind in kinds {
            self.get(*kind).update(cx, |_, cx| cx.notify());
        }
    }

    pub(crate) fn redraw_all(&self, cx: &mut Context<Workspace>) {
        for panel in &self.all {
            panel.update(cx, |_, cx| cx.notify());
        }
    }

    /// The panel as an element. Its size is set here, as GPUI has to know it
    /// without drawing the panel.
    pub(crate) fn element(&self, kind: PanelKind) -> AnyView {
        let style = StyleRefinement::default();
        let style = match kind {
            PanelKind::Header => style.w_full().h(px(44.)).flex_none(),
            PanelKind::Assets => style.w(px(300.)).h_full().flex_none(),
            PanelKind::Preview => style.flex_1().min_w(px(0.)).h_full(),
            PanelKind::Inspector => style.w(px(320.)).h_full().flex_none(),
            PanelKind::Timeline => style.size_full(),
            PanelKind::Playhead => style.absolute().top_0().left_0().size_full(),
        };
        AnyView::from(self.get(kind).clone()).cached(style)
    }
}

/// Redraws what an editor event affects.
pub(crate) fn on_editor_event(workspace: &mut Workspace, editor: Entity<crate::state::Editor>, event: &EditorEvent, cx: &mut Context<Workspace>) {
    match event {
        EditorEvent::PreviewFrame => workspace.panels.redraw(&[PanelKind::Preview], cx),
        EditorEvent::TimelineView => workspace.panels.redraw(&[PanelKind::Timeline, PanelKind::Playhead], cx),
        EditorEvent::PlayheadMoved => {
            workspace.panels.redraw(&[PanelKind::Preview, PanelKind::Playhead], cx);
            // The inspector shows animated properties at the playhead.
            if editor.read(cx).primary_selection().is_some_and(|(_, element)| element.animations.is_some()) {
                workspace.panels.redraw(&[PanelKind::Inspector], cx);
            }
        }
    }
}
