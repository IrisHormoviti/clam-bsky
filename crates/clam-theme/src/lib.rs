//! The theme manifest and store, shared by the `clam-theme` tool and the shell.
//!
//! A theme is a directory whose `.directory` is the manifest. The shell reads
//! it to paint itself; the tool validates it, resolves the active one and
//! applies it.

pub mod paths;
pub mod theme;
