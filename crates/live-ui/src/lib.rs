//! Native UI: docking workspace built on gpui-kit / gpui-component's dock system.
//!
//! The UI is a view over the engine. Nothing here owns capture, composition or output, so closing
//! or rearranging panels cannot interrupt a stream.

mod add_source;
mod brands;
mod components;
mod dialogs;
mod filters;
mod menu;
mod modal;
mod moderation;
mod output_controls;
mod pairing;
mod library;
mod panels;
mod preview;
mod report;
mod settings;
mod theme;
mod updates;
mod workspace;

pub use workspace::run;
