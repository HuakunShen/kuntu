//! Store layout. Unix pins every directory by descriptor (`unix`). Other platforms get a
//! path-based store (`windows`) that supports private stores only; kuntu-index refuses
//! shared stores there because they need descriptor pinning.
#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::*;

#[cfg(not(unix))]
mod windows;
#[cfg(not(unix))]
pub use windows::*;
