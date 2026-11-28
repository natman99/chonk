//! chonk-core: the headless meme/quote-card engine.
//!
//! No GUI dependency: documents are composited to `tiny_skia::Pixmap`s, which
//! any front-end (GPUI window, CLI, clipboard) can consume.

pub mod arrow;
pub use arrow::{ArrowKind, arrow_bounds, arrow_offset, render_arrow};
pub mod bubble;
pub mod codecs;
pub mod document;
pub mod face;
pub mod filters;
pub mod fry;
pub mod palette;
pub mod quote;
pub mod render;
pub mod save;
pub mod smart;
pub mod svg;
pub mod template;
pub mod text;
pub mod watermark;

pub use document::{
    Background, BlendMode, Document, Layer, LayerKind, Shadow, Slot, SlotKind, TextAlign,
    TextStyle, Transform,
};
pub use quote::{QuoteBackground, QuoteSpec, quote_document};
pub use render::Renderer;

pub use tiny_skia;
