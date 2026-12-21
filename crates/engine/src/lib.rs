//! OpenCut's engine: turns a project into pictures and sound. Builds each
//! frame's layers (`scene`), composites them on the GPU with the shared
//! compositor (`renderer`), mixes audio (`mixer`), and exports (`export`).

pub mod export;
pub mod mixer;
pub mod renderer;
pub mod scene;
pub mod sources;
mod streams;

pub use renderer::Renderer;
pub use sources::{AudioSources, MediaCache, SAMPLE_RATE};
