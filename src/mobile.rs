use serde::Deserialize;
use serde::de::DeserializeOwned;
use tauri::plugin::mobile::{ErrorResponse, PluginInvokeError};
use tauri::plugin::{PluginApi, PluginHandle};
use tauri::{AppHandle, Runtime};

use crate::not_yet_known::{status_error, supported_types_error};
use crate::{ConnectionStatus, ConnectionType};

#[cfg(target_os = "android")]
const PLUGIN_IDENTIFIER: &str = "org.silvermine.plugin.connectivity";
#[cfg(target_os = "ios")]
tauri::ios_plugin_binding!(init_plugin_connectivity);

const COMMAND_CONNECTION_STATUS: &str = "connectionStatus";
const COMMAND_SUPPORTED_CONNECTION_TYPES: &str = "supportedConnectionTypes";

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

   Ok(Connectivity(handle))
}

/// Access to the mobile connectivity APIs.
pub struct Connectivity<R: Runtime>(PluginHandle<R>);

impl<R: Runtime> Connectivity<R> {
   /// Returns the current network connection status.
   ///
   /// On iOS, a call made before the platform reports its first network path
   /// returns [`crate::Error::NotYetKnown`].
   pub fn connection_status(&self) -> crate::Result<ConnectionStatus> {
      // Calls the native `connectionStatus` command, implemented by
      // `ConnectivityPlugin` on Android and the iOS plugin on iOS.
      self
         .0
         .run_mobile_plugin(COMMAND_CONNECTION_STATUS, ())
         .map_err(|error| status_error(rejection_code(&error), error.to_string()))
   }

   /// Returns the connection transport classes reported by the mobile backend.
   ///
   /// On iOS, a call made before the platform reports its first network path
   /// returns [`crate::Error::SupportedConnectionTypesNotYetKnown`].
   pub fn supported_connection_types(&self) -> crate::Result<Vec<ConnectionType>> {
      let result: MobileSupportedConnectionTypes = self
         .0
         .run_mobile_plugin(COMMAND_SUPPORTED_CONNECTION_TYPES, ())
         .map_err(|error| supported_types_error(rejection_code(&error), error.to_string()))?;
      Ok(result.value)
   }
}
