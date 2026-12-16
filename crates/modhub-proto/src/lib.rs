//! Pure protocol definitions for the modular control-hub family (no I/O).
//!
//! Everything here is derived from interoperability notes; see `docs/protocol.md`.

pub mod descriptor;
pub mod input;
pub mod model;
pub mod packet;

pub use model::{Family, Model, lookup};
