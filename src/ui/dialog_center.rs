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

/// Centers a dialog vertically. Dialogs only accept a top offset, so this measures
/// the rendered height through probes in the title and the footer.
///
/// Create one per dialog, outside its builder: wrap the title with [`Self::title`],
/// add [`Self::footer_probe`] to a `relative()` footer, and pass
/// [`Self::margin_top`] to the dialog.
#[derive(Clone, Default)]
pub struct DialogCentering(Rc<Cell<DialogEdges>>);

impl DialogCentering {
    pub fn margin_top(&self, window: &Window) -> Pixels {
        let height = self.0.get().height().unwrap_or(ESTIMATED_DIALOG_HEIGHT);
        ((window.viewport_size().height - height) / 2.).max(px(0.))
    }

    pub fn title(&self, title: impl IntoElement) -> Div {
        div().relative().child(title).child(self.probe(Edge::Top))
    }

    pub fn footer_probe(&self) -> impl IntoElement {
        self.probe(Edge::Bottom)
    }

    /// Invisible overlay recording its parent's top or bottom edge.
    fn probe(&self, edge: Edge) -> impl IntoElement {
        let edges = self.0.clone();
        canvas(
            move |bounds, window, _| {
                let old = edges.get();
                let mut new = old;
                match edge {
                    Edge::Top => new.top = Some(bounds.top()),
                    Edge::Bottom => new.bottom = Some(bounds.bottom()),
                }
                edges.set(new);
                // Edges also move while the dialog animates in; only a new height needs a re-layout.
                if new.height().is_some() && new.height() != old.height() {
                    window.on_next_frame(|window, _| window.refresh());
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
    }
}
