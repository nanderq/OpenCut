//! OpenCut's editor core: the project model and every edit operation, with
//! no GPU or media dependencies. Ported from the web editor in `apps/web/src`.

pub mod animation;
pub mod color;
pub mod history;
pub mod model;
pub mod params;
pub mod retime;
pub mod subtitles;
pub mod timeline;
pub mod transitions;

pub use model::*;
