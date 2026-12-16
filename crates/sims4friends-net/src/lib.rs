//! Sims4Friends networking: host server, client connection, handshake, file
//! transfer, LAN discovery, address rules and the loopback bridge to the
//! in-game mod.
//!
//! Everything here uses std threads and blocking sockets. The wire format
//! lives in `sims4friends-proto` and is not touched by this crate.

pub mod addr;
pub mod client;
mod conn;
pub mod discovery;
pub mod host;
pub mod ipc;
pub mod text;

#[cfg(test)]
mod tests;

/// Supplied by the host side: maps a file request to a file on disk.
pub trait FileProvider: Send + Sync {
    /// Path + display name for a request; `None` = not available.
    ///
    /// `name` has already been validated by the host (see
    /// [`host::is_safe_relative_name`]): it is either empty or a relative
    /// path with `/` separators and no `..`, drive letters or backslashes.
    fn resolve(&self, what: sims4friends_proto::FileKind, name: &str) -> Option<(std::path::PathBuf, String)>;
}
