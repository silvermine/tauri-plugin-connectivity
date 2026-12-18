use std::sync::{Arc, Mutex, PoisonError};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::plugin::mobile::{ErrorResponse, PluginInvokeError};
use tauri::plugin::{PluginApi, PluginHandle};
use tauri::{AppHandle, Runtime};
use tracing::{debug, warn};

use crate::not_yet_known::{status_error, supported_types_error};
use crate::observer::StatusPublisher;
use crate::{ConnectionStatus, ConnectionType};

#[cfg(target_os = "android")]
const PLUGIN_IDENTIFIER: &str = "org.silvermine.plugin.connectivity";
#[cfg(target_os = "ios")]
tauri::ios_plugin_binding!(init_plugin_connectivity);

const COMMAND_CONNECTION_STATUS: &str = "connectionStatus";
const COMMAND_SUPPORTED_CONNECTION_TYPES: &str = "supportedConnectionTypes";
const COMMAND_OBSERVE_CONNECTION_STATUS: &str = "observeConnectionStatus";

/// Arguments of the native `observeConnectionStatus` command.
#[derive(Serialize)]
struct ObservePayload {
   /// Receives every status the native observer reports after it starts.
   channel: Channel,
}

#[derive(Debug, Deserialize)]
struct MobileSupportedConnectionTypes {
   value: Vec<ConnectionType>,
}

fn detection_error(error: PluginInvokeError) -> crate::Error {
   crate::Error::DetectionFailed {
      message: error.to_string(),
      code: None,
   }
}

/// Returns the code that the native side rejected the call with, if any.
fn rejection_code(error: &PluginInvokeError) -> Option<&str> {
   match error {
      PluginInvokeError::InvokeRejected(ErrorResponse { code, .. }) => code.as_deref(),
      _ => None,
   }
}

/// Initializes the Rust-side bridge to the native mobile plugin.
pub fn init<R: Runtime, C: DeserializeOwned>(
   _app: &AppHandle<R>,
   api: PluginApi<R, C>,
) -> crate::Result<Connectivity<R>> {
   #[cfg(target_os = "android")]
   let handle = api
      .register_android_plugin(PLUGIN_IDENTIFIER, "ConnectivityPlugin")
      .map_err(detection_error)?;
   #[cfg(target_os = "ios")]
   let handle = api
      .register_ios_plugin(init_plugin_connectivity)
      .map_err(detection_error)?;

   Ok(Connectivity {
      handle,
      observing: Mutex::new(false),
   })
}

/// Access to the mobile connectivity APIs.
pub struct Connectivity<R: Runtime> {
   handle: PluginHandle<R>,
   observing: Mutex<bool>,
}

impl<R: Runtime> Connectivity<R> {
   /// Starts the native observer once. Later calls do nothing.
   ///
   /// The native side answers with the current status, or with nothing before
   /// the platform reports one, and then sends each status its change
   /// callbacks report through a channel. Both go to `publisher`, which drops
   /// repeats. The observer lives for the rest of the process. A failed start
   /// is not remembered, so the next call tries again.
   pub(crate) fn ensure_observing(&self, publisher: &Arc<StatusPublisher>) -> crate::Result<()> {
      let mut observing = self
         .observing
         .lock()
         .unwrap_or_else(PoisonError::into_inner);

      if *observing {
         return Ok(());
      }

      let channel_publisher = Arc::clone(publisher);
      let channel = Channel::new(move |body: InvokeResponseBody| {
         // A ticket taken on arrival orders these updates after the initial
         // answer below, whose ticket was taken before the native call.
         let ticket = channel_publisher.begin_read();

         match body.deserialize::<ConnectionStatus>() {
            Ok(status) => {
               channel_publisher.publish(ticket, status);
            }
            Err(error) => warn!(%error, "ignoring an unreadable native connection status"),
         }
         Ok(())
      });
      let ticket = publisher.begin_read();
      let status: Option<ConnectionStatus> = self
         .handle
         .run_mobile_plugin(
            COMMAND_OBSERVE_CONNECTION_STATUS,
            ObservePayload { channel },
         )
         .map_err(detection_error)?;

      match status {
         Some(status) => {
            debug!(?status, "started the native connection status observer");
            publisher.publish(ticket, status);
         }
         // The channel sends the first status once the platform reports it.
         None => debug!("started the native connection status observer before the status is known"),
      }
      *observing = true;
      Ok(())
   }

   /// Returns the current network connection status.
   ///
   /// On iOS, a call made before the platform reports its first network path
   /// returns [`crate::Error::NotYetKnown`].
   pub fn connection_status(&self) -> crate::Result<ConnectionStatus> {
      // Calls the native `connectionStatus` command, implemented by
      // `ConnectivityPlugin` on Android and the iOS plugin on iOS.
      self
         .handle
         .run_mobile_plugin(COMMAND_CONNECTION_STATUS, ())
         .map_err(|error| status_error(rejection_code(&error), error.to_string()))
   }

   /// Returns the connection transport classes reported by the mobile backend.
   ///
   /// On iOS, a call made before the platform reports its first network path
   /// returns [`crate::Error::SupportedConnectionTypesNotYetKnown`].
   pub fn supported_connection_types(&self) -> crate::Result<Vec<ConnectionType>> {
      let result: MobileSupportedConnectionTypes = self
         .handle
         .run_mobile_plugin(COMMAND_SUPPORTED_CONNECTION_TYPES, ())
         .map_err(|error| supported_types_error(rejection_code(&error), error.to_string()))?;
      Ok(result.value)
   }
}
