use std::collections::VecDeque;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Mutex};

use sage_core::sync::lock;

use super::{MermaidError, RenderedDiagram, render_mermaid_svg, render_svg_diagram};

const MAX_FINISHED: usize = 24;
const MAX_FINISHED_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DiagramId {
    pub(super) text: (u64, usize),
    pub(super) raw: bool,
    pub(super) dark: bool,
    theme: u32,
}

impl DiagramId {
    pub fn of(src: &str, raw: bool, dark: bool) -> Self {
        let mut hasher = DefaultHasher::new();
        src.hash(&mut hasher);
        Self {
            text: (hasher.finish(), src.len()),
            raw,
            dark: !raw && dark,
            theme: if raw {
                0
            } else {
                sage_gpui_core::theme::active_diagram_theme_fingerprint(dark)
            },
        }
    }
}

type Finished = VecDeque<(DiagramId, Arc<RenderedDiagram>)>;

static FINISHED: Mutex<Finished> = Mutex::new(VecDeque::new());

pub(super) fn render_diagram(
    source: &str,
    is_raw_svg: bool,
    dark: bool,
) -> Result<Arc<RenderedDiagram>, MermaidError> {
    if is_raw_svg {
        return render_svg_diagram(source).map(Arc::new);
    }
    let id = DiagramId::of(source, is_raw_svg, dark);
    let known = lock(&FINISHED)
        .iter()
        .find(|(known, _)| *known == id)
        .map(|(_, drawn)| Arc::clone(drawn));
    let drawn = match known {
        Some(drawn) => drawn,
        None => Arc::new(render_mermaid_svg(source, dark)?),
    };
    keep(&mut lock(&FINISHED), id, Arc::clone(&drawn));
    Ok(drawn)
}

fn keep(finished: &mut Finished, id: DiagramId, drawn: Arc<RenderedDiagram>) {
    finished.retain(|(known, _)| *known != id);
    finished.push_back((id, drawn));
    let bytes = |finished: &Finished| -> usize {
        let drawings = finished.iter().map(|(_, drawn)| drawn.byte_size());
        drawings.sum()
    };
    while finished.len() > MAX_FINISHED || bytes(finished) > MAX_FINISHED_BYTES {
        finished.pop_front();
    }
}
