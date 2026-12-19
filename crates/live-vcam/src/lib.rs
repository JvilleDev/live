//! Live's virtual camera: a DirectShow capture filter (this crate built as a DLL, which the apps
//! that list cameras load because it is registered as one) and the Live side of it, which registers
//! the DLL for the current user and hands it pictures through shared memory.
//!
//! Nothing is injected anywhere: an app loads the filter only when its camera list asks for it.

#[cfg(windows)]
mod filter;
#[cfg(windows)]
mod register;
#[cfg(windows)]
mod shared;
mod frame;

#[cfg(windows)]
pub use register::{register, unregister};
#[cfg(windows)]
pub use shared::Sink;

/// The picture the camera delivers.
pub const WIDTH: u32 = 1280;
pub const HEIGHT: u32 = 720;
pub const FPS: u32 = 30;
/// Name the apps list it under.
pub const NAME: &str = "Live Virtual Camera";
/// File name of the built filter.
pub const DLL: &str = "live_vcam.dll";
