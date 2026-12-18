use tauri::{AppHandle, Runtime, command};
use tracing::{debug, warn};

use crate::observer::StatusSnapshot;
use crate::{ConnectionStatus, ConnectionType, ConnectivityExt, Error, Result};

/// Returns the current network connection status.
///
/// On platforms without an implementation, this returns [`crate::Error::Unsupported`].
/// A platform that reports the status asynchronously returns
/// [`crate::Error::NotYetKnown`] until its first report.
#[command]
pub(crate) async fn connection_status<R: Runtime>(_app: AppHandle<R>) -> Result<ConnectionStatus> {
   debug!("received frontend request for connection_status");

   #[cfg(mobile)]
   let result = _app.connectivity().connection_status();

   #[cfg(desktop)]
   let result = tauri::async_runtime::spawn_blocking(connectivity::connection_status)
      .await
      .map_err(|error| Error::DetectionFailed {
         message: format!("connection status worker failed: {error}"),
         code: None,
      })?;

   match result {
      Ok(status) => {
         debug!(?status, "returning connection status to frontend");
         Ok(status)
      }
      // An expected answer until the platform first reports a status.
      Err(error @ Error::NotYetKnown) => {
         debug!("the connection status is not known yet");
         Err(error)
      }
      Err(error) => {
         warn!(%error, "failed to resolve connection status");
         Err(error)
      }
   }
}

/// Returns the connection transport classes reported by the platform backend.
///
/// An empty vector means detection succeeded but found no supported transports.
/// The meaning is platform-specific: Apple backends report interfaces available
/// to the current satisfied path, while other backends can report present
/// hardware or currently visible networks.
/// Backends that recover at least one transport can return a best-effort partial
/// result when another interface cannot be inspected. Detection failures that
/// prevent recovery return [`crate::Error::SupportedConnectionTypesDetectionFailed`].
/// On platforms without an implementation, this returns
/// [`crate::Error::SupportedConnectionTypesUnsupported`]. A platform that reports
/// its network path asynchronously returns
/// [`crate::Error::SupportedConnectionTypesNotYetKnown`] until its first report.
#[command]
pub(crate) async fn supported_connection_types<R: Runtime>(
   _app: AppHandle<R>,
) -> Result<Vec<ConnectionType>> {
   debug!("received frontend request for supported_connection_types");

   #[cfg(mobile)]
   let result = _app.connectivity().supported_connection_types();

   #[cfg(desktop)]
   let result = tauri::async_runtime::spawn_blocking(connectivity::supported_connection_types)
      .await
      .map_err(|error| Error::SupportedConnectionTypesDetectionFailed {
         message: format!("supported connection types worker failed: {error}"),
         code: None,
      })?;

   match result {
      Ok(connection_types) => {
         debug!(
            ?connection_types,
            "returning supported connection types to frontend"
         );
         Ok(connection_types)
      }
      // An expected answer until the platform first reports a network path.
      Err(error @ Error::SupportedConnectionTypesNotYetKnown) => {
         debug!("the supported connection types are not known yet");
         Err(error)
      }
      Err(error) => {
         warn!(%error, "failed to resolve supported connection types");
         Err(error)
      }
   }
}

/// Starts watching for connection changes and returns the current status with
/// its sequence number, or `null` when the platform has not reported a status
/// yet.
///
/// Changes arrive as the `connectivity://connection-status-changed` event. The
/// frontend listens for it before it calls this command, and uses `sequence` to
/// apply only the newest of the answer and the events. When this returns `null`,
/// the first event carries the first status.
#[command]
pub(crate) async fn observe_connection_status<R: Runtime>(
   app: AppHandle<R>,
) -> Result<Option<StatusSnapshot>> {
   debug!("received frontend request for observe_connection_status");

   // Starting the observer can wait on the platform (a D-Bus round trip, or the
   // native mobile bridge), so keep it off the async runtime.
   tauri::async_runtime::spawn_blocking(move || app.connectivity().observe())
      .await
      .map_err(|error| Error::DetectionFailed {
         message: format!("connection status observer worker failed: {error}"),
         code: None,
      })?
      .inspect(|snapshot| debug!(?snapshot, "observing connection status for the frontend"))
}

#[cfg(test)]
mod tests {
   use rstest::rstest;

   const GUEST_JS: &str = include_str!("../guest-js/index.ts");

   #[rstest]
   #[case::connection_status("connection_status")]
   #[case::supported_connection_types("supported_connection_types")]
   #[case::observe_connection_status("observe_connection_status")]
   fn the_guest_js_invokes_each_command_by_its_name(#[case] command: &str) {
      assert!(GUEST_JS.contains(&format!("'plugin:connectivity|{command}'")));
   }
}
