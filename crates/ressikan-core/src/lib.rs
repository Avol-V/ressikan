//! The core of the Ressikan scrobble server: the data model and the SQLite
//! storage.
//!
//! Nothing in this crate knows about HTTP. The `ressikan` binary crate turns
//! requests into calls of this library, and the tests call it directly.
