//! Tauri-independent network connectivity detection for desktop platforms.
//!
//! The crate exposes the same synchronous detection APIs on Windows, Linux,
//! and macOS. Callers running inside an async runtime should invoke them on a
//! blocking worker thread.
//!
//! On macOS, the status comes from a path monitor that reports asynchronously,
//! so a call made before its first update returns [`Error::NotYetKnown`] or
//! [`Error::SupportedConnectionTypesNotYetKnown`]. [`watch_connection_changes`]
//! notifies once that update is stored.
//!
//! ```no_run
//! match connectivity::connection_status() {
//!    Ok(status) => println!("connected: {}", status.connected),
//!    Err(connectivity::Error::NotYetKnown) => println!("status not known yet"),
//!    Err(error) => return Err(error),
//! }
//!
//! match connectivity::supported_connection_types() {
//!    Ok(supported_types) => println!("supported transports: {supported_types:?}"),
//!    Err(connectivity::Error::SupportedConnectionTypesNotYetKnown) => {
//!       println!("supported transports not known yet");
//!    }
//!    Err(error) => return Err(error),
//! }
//! # Ok::<(), connectivity::Error>(())
//! ```

mod error;
mod platform;
mod types;

use std::fmt;
use std::sync::Arc;

pub use error::{Error, Result};
pub use types::{ConnectionStatus, ConnectionType};

/// Keeps a change watcher registered. Dropping it stops the notifications.
///
/// Created by [`watch_connection_changes`].
#[must_use = "dropping the watcher stops change notifications"]
pub struct ConnectionWatcher {
   _inner: platform::ConnectionWatcher,
}

impl fmt::Debug for ConnectionWatcher {
   fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
      formatter.write_str("ConnectionWatcher")
   }
}

// A watcher is held in shared application state, so every backend's watcher
// must be safe to move and share across threads.
const _: fn() = || {
   fn assert_send_sync<T: Send + Sync>() {}
   assert_send_sync::<ConnectionWatcher>();
};

/// Returns the current network connection status reported by the platform.
///
/// Windows and Linux query their platform backends when this function is called.
/// On macOS, the result comes from the latest asynchronous path-monitor update.
/// The first call to this function, [`supported_connection_types`], or
/// [`watch_connection_changes`] starts the monitor, and until its first update
/// arrives, this returns [`Error::NotYetKnown`]. To learn when the status
/// becomes known, register with [`watch_connection_changes`] before reading it.
///
/// # Errors
///
/// Returns [`Error::Unsupported`] when the target has no connectivity backend,
/// [`Error::NotYetKnown`] on macOS before the first path update, or
/// [`Error::DetectionFailed`] when the platform cannot determine the status.
pub fn connection_status() -> Result<ConnectionStatus> {
   platform::connection_status()
}

/// Returns the connection transport classes reported by the platform.
///
/// Windows and Linux enumerate present adapters or devices, while macOS reports
/// only interfaces on the current satisfied network path. The result is
/// deduplicated, excludes [`ConnectionType::Unknown`], and can be a best-effort
/// partial inventory when at least one transport was recovered.
///
/// # Errors
///
/// Returns [`Error::SupportedConnectionTypesUnsupported`] when the target has no
/// inventory backend, [`Error::SupportedConnectionTypesNotYetKnown`] on macOS
/// before the path monitor's first update (see [`connection_status`]), or
/// [`Error::SupportedConnectionTypesDetectionFailed`] when no transport can be
/// recovered after a platform failure.
pub fn supported_connection_types() -> Result<Vec<ConnectionType>> {
   platform::supported_connection_types()
}

/// Calls `on_change` whenever the platform reports that the connection may
/// have changed, until the returned [`ConnectionWatcher`] is dropped.
///
/// The callback carries no status: call [`connection_status`] to read it. A
/// notification does not guarantee that the status changed, and several
/// platform changes can arrive as one notification, so compare what you read
/// with what you last read.
///
/// The platform sources are:
/// - **macOS:** each update of the path monitor behind [`connection_status`],
///   delivered after the update is stored, so a read from the callback returns
///   it. The first update notifies too, so a read that returned
///   [`Error::NotYetKnown`] after the watcher registered is followed by a
///   notification once the status is known
/// - **Windows:** `NetworkInformation.NetworkStatusChanged`; the connectivity
///   level can take time to determine, and Microsoft recommends reading it
///   again on each event, so read it from the callback rather than relying on
///   an earlier read
/// - **Linux:** changes of NetworkManager's root status properties
///   (`Connectivity`, `ConnectivityCheckEnabled`, `State`,
///   `PrimaryConnection`, and `Metered`), NetworkManager starting or stopping,
///   and one more check 5 seconds after the watcher subscribes or the last of
///   those since; while the system bus is unavailable, NetworkManager is not
///   running, or NetworkManager did not answer at the last check, a check every
///   5 seconds. ModemManager is not watched, so a roaming change shows up with
///   the next NetworkManager change
///
/// The callback runs outside any lock, so it can read the status. It runs on a
/// thread of the watcher on Linux, on the path monitor's queue on macOS, and on
/// a system thread pool thread on Windows, so keep it short. On macOS, the
/// next path update waits until every callback returns, so
/// [`connection_status`] answers the previous status meanwhile. On Windows,
/// calls are not serialized and can overlap. A notification already in
/// progress can still call it once after the watcher is dropped.
///
/// # Errors
///
/// Returns [`Error::Unsupported`] when the target has no connectivity backend,
/// or [`Error::DetectionFailed`] when the platform refuses the registration.
pub fn watch_connection_changes<F>(on_change: F) -> Result<ConnectionWatcher>
where
   F: Fn() + Send + Sync + 'static,
{
   platform::watch_connection_changes(Arc::new(on_change))
      .map(|inner| ConnectionWatcher { _inner: inner })
}
