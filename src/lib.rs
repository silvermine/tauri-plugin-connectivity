mod commands;
#[cfg(mobile)]
mod mobile;
mod not_yet_known;

pub use connectivity::{ConnectionStatus, ConnectionType, Error, Result};

use tauri::{Manager, Runtime, plugin::TauriPlugin};
use tracing::debug;

/// Provides connectivity detection for the current platform.
///
/// This is the Tauri-managed wrapper around the standalone `connectivity`
/// crate's desktop detection APIs.
#[cfg(desktop)]
pub struct Connectivity;

#[cfg(mobile)]
pub struct Connectivity<R: Runtime>(mobile::Connectivity<R>);

#[cfg(desktop)]
impl Connectivity {
   /// Returns the current network connection status.
   ///
   /// On macOS, a call made before the platform's first network path update
   /// returns [`Error::NotYetKnown`].
   pub fn connection_status(&self) -> Result<ConnectionStatus> {
      debug!("querying connectivity status from plugin state");
      connectivity::connection_status()
   }

   /// Returns the connection transport classes reported by the platform.
   ///
   /// Windows and Linux enumerate present adapters or devices, while macOS
   /// reports only interfaces available to the current satisfied network path.
   /// A recovered inventory can be a best-effort partial result.
   ///
   /// On macOS, a call made before the platform's first network path update
   /// returns [`Error::SupportedConnectionTypesNotYetKnown`].
   pub fn supported_connection_types(&self) -> Result<Vec<ConnectionType>> {
      debug!("querying supported connection types from plugin state");
      connectivity::supported_connection_types()
   }
}

#[cfg(mobile)]
impl<R: Runtime> Connectivity<R> {
   /// Returns the current network connection status.
   ///
   /// On iOS, a call made before the platform's first network path update
   /// returns [`Error::NotYetKnown`].
   pub fn connection_status(&self) -> Result<ConnectionStatus> {
      debug!("querying mobile connectivity status from plugin state");
      self.0.connection_status()
   }

   /// Returns the connection transport classes reported by the platform.
   ///
   /// Android combines declared hardware features with currently visible
   /// networks, while iOS reports only interfaces available to the current
   /// satisfied network path. A recovered inventory can be a best-effort
   /// partial result.
   ///
   /// On iOS, a call made before the platform's first network path update
   /// returns [`Error::SupportedConnectionTypesNotYetKnown`].
   pub fn supported_connection_types(&self) -> Result<Vec<ConnectionType>> {
      debug!("querying mobile supported connection types from plugin state");
      self.0.supported_connection_types()
   }
}

/// Extensions to [`tauri::App`], [`tauri::AppHandle`] and [`tauri::Window`] to
/// access the connectivity APIs.
#[cfg(desktop)]
pub trait ConnectivityExt<R: Runtime> {
   fn connectivity(&self) -> &Connectivity;
}

#[cfg(mobile)]
pub trait ConnectivityExt<R: Runtime> {
   fn connectivity(&self) -> &Connectivity<R>;
}

#[cfg(desktop)]
impl<R: Runtime, T: Manager<R>> ConnectivityExt<R> for T {
   fn connectivity(&self) -> &Connectivity {
      self.state::<Connectivity>().inner()
   }
}

#[cfg(mobile)]
impl<R: Runtime, T: Manager<R>> ConnectivityExt<R> for T {
   fn connectivity(&self) -> &Connectivity<R> {
      self.state::<Connectivity<R>>().inner()
   }
}

/// Initializes the connectivity plugin.
///
/// # Examples
///
/// ```no_run
/// tauri::Builder::default()
///    .plugin(tauri_plugin_connectivity::init())
///    .run(tauri::generate_context!("examples/tauri-app/src-tauri/tauri.conf.json"))
///    .expect("error while running tauri application");
/// ```
pub fn init<R: Runtime>() -> TauriPlugin<R> {
   tauri::plugin::Builder::new("connectivity")
      .invoke_handler(tauri::generate_handler![
         commands::connection_status,
         commands::supported_connection_types
      ])
      .setup(|app, _api| {
         debug!("registering connectivity plugin state");

         #[cfg(desktop)]
         app.manage(Connectivity);

         #[cfg(target_os = "macos")]
         {
            // Start the path monitor early, so its first update, which arrives
            // asynchronously, has normally landed long before the webview loads
            // and the frontend makes its first call. This read only starts the
            // monitor, and can itself return `Error::NotYetKnown`.
            let _ = connectivity::connection_status();
         }

         #[cfg(mobile)]
         {
            let connectivity = mobile::init(app, _api)?;
            app.manage(Connectivity(connectivity));
         }
         Ok(())
      })
      .build()
}
