//! Rust-native desktop connectivity backends.
//!
//! Mobile platforms are intentionally outside this crate's detection scope.
//!
//! Each backend provides `connection_status`, `supported_connection_types`,
//! and `watch_connection_changes`, which returns a backend `ConnectionWatcher`
//! that is `Send + Sync` and stops its notifications when dropped.

use std::sync::Arc;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
mod unsupported;
#[cfg(target_os = "windows")]
mod windows;

/// The callback a backend calls when the connection may have changed.
pub(crate) type ChangeCallback = Arc<dyn Fn() + Send + Sync + 'static>;

#[cfg(target_os = "linux")]
pub(crate) use linux::{
   ConnectionWatcher, connection_status, supported_connection_types, watch_connection_changes,
};
#[cfg(target_os = "macos")]
pub(crate) use macos::{
   ConnectionWatcher, connection_status, supported_connection_types, watch_connection_changes,
};
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
pub(crate) use unsupported::{
   ConnectionWatcher, connection_status, supported_connection_types, watch_connection_changes,
};
#[cfg(target_os = "windows")]
pub(crate) use windows::{
   ConnectionWatcher, connection_status, supported_connection_types, watch_connection_changes,
};
