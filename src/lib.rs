//! Freedom core: scanning, artifact detection and queries over the scanned
//! tree. The GPUI front end lives in `main.rs` and `ui/`.

pub mod access;
pub mod artifacts;
pub mod engine;
pub mod proto;
pub mod index;
pub mod watch;
pub mod model;
pub mod remove;
pub mod scan;
pub mod trashcan;
pub mod treemap;
