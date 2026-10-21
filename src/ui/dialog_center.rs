use gpui_kit::*;
use std::cell::Cell;
use std::rc::Rc;

/// Used until the dialog has been laid out once.
const ESTIMATED_DIALOG_HEIGHT: Pixels = px(440.);
/// The dialog surface's padding above the title and below the footer.
const DIALOG_PADDING: Pixels = px(16.);

/// Window positions of the dialog's title top and footer bottom, from the last frame.
#[derive(Clone, Copy, Default, PartialEq)]
struct DialogEdges {
    top: Option<Pixels>,
    bottom: Option<Pixels>,
}

impl DialogEdges {
    /// Title top → footer bottom, plus bottom surface padding (dialogs use `.pt_0()`).
    fn height(self) -> Option<Pixels> {
        Some(self.bottom? - self.top? + DIALOG_PADDING)
    }
}

#[derive(Clone, Copy)]
enum Edge {
    Top,
    Bottom,
}

#[derive(Clone, Copy, Default)]
struct DialogCenterState {
    edges: DialogEdges,
    /// Once set from the first real measure, later height growth expands downward.
    frozen_top: Option<Pixels>,
    /// Viewport height when `frozen_top` was set; mismatch clears the freeze (fullscreen/resize).
    frozen_viewport_h: Option<Pixels>,
}

/// Centers a dialog vertically. Dialogs only accept a top offset, so this measures
/// the rendered height through probes in the title and the footer.
///
/// Create one per dialog, outside its builder: wrap the title with [`Self::title`],
/// add [`Self::footer_probe`] to a `relative()` footer, and pass
/// [`Self::margin_top`] to the dialog.
///
/// After the first measured layout, [`Self::margin_top`] stays fixed so content that
/// grows (e.g. expanding feedback) pushes the dialog downward instead of re-centering.
#[derive(Clone, Default)]
pub struct DialogCentering(Rc<Cell<DialogCenterState>>);

impl DialogCentering {
    pub fn has_measured(&self) -> bool {
        self.0.get().edges.height().is_some()
    }

    /// 0 until probes have a height so the first visible frame is already centered.
    pub fn reveal_opacity(&self) -> f32 {
        if self.has_measured() { 1. } else { 0. }
    }

    /// Forgets the frozen center and the measured edges, so the next
    /// frames re-measure and re-center like a freshly opened dialog.
    /// Needed after a temporary geometry (e.g. fullscreen) overwrote the
    /// probe edges: otherwise a lost freeze would be recomputed from the
    /// stale, oversized height and wrongly re-frozen near the top.
    pub fn reset(&self) {
        self.0.set(DialogCenterState::default());
    }

    pub fn margin_top(&self, window: &Window) -> Pixels {
        let mut state = self.0.get();
        let viewport_h = window.viewport_size().height;
        // Fullscreen / window resize: drop the freeze and re-center for the new viewport.
        if state.frozen_viewport_h.is_some_and(|h| h != viewport_h) {
            state.frozen_top = None;
            state.frozen_viewport_h = None;
        }
        if let Some(top) = state.frozen_top {
            return top;
        }
        let height = state.edges.height().unwrap_or(ESTIMATED_DIALOG_HEIGHT);
        // Whole pixels avoid half-pixel centers flipping by 1px across layouts.
        let top = ((viewport_h - height) / 2.).max(px(0.)).round();
        if state.edges.height().is_some() {
            state.frozen_top = Some(top);
            state.frozen_viewport_h = Some(viewport_h);
            self.0.set(state);
        }
        top
    }

    pub fn title(&self, title: impl IntoElement) -> Div {
        div().relative().child(title).child(self.probe(Edge::Top))
    }

    pub fn footer_probe(&self) -> impl IntoElement {
        self.probe(Edge::Bottom)
    }

    /// Invisible overlay recording its parent's top or bottom edge.
    fn probe(&self, edge: Edge) -> impl IntoElement {
        let state = self.0.clone();
        canvas(
            move |bounds, window, _| {
                let old = state.get();
                let mut new = old;
                match edge {
                    Edge::Top => new.edges.top = Some(bounds.top()),
                    Edge::Bottom => new.edges.bottom = Some(bounds.bottom()),
                }
                state.set(new);
                // After the top is frozen, height changes (e.g. expanding footer detail) must not
                // re-trigger centering refresh — that causes a ~1px remeasure twitch.
                if new.frozen_top.is_none()
                    && new.edges.height().is_some()
                    && new.edges.height() != old.edges.height()
                {
                    window.on_next_frame(|window, _| window.refresh());
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
    }
}
