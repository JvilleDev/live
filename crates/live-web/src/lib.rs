//! Web pages as video sources (OBS's "browser source"), rendered by the installed Microsoft Edge
//! running headless: no window exists, so nothing can take focus. Frames arrive over the DevTools
//! protocol with transparency preserved; sound goes to the default output device.
//!
//! Widget addresses usually carry secret tokens: they are never logged or put in error messages,
//! and never passed on the command line.

mod host;
mod page;
mod visit;

pub use host::Host;
pub use page::{Page, PageSpec};
pub use visit::{Site, Visit, VisitError, sign_in, watch};
