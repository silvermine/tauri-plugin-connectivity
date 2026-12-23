mod commands;
#[cfg(mobile)]
mod mobile;
mod not_yet_known;
mod observer;

use std::sync::Arc;

pub use connectivity::{ConnectionStatus, ConnectionType, Error, Result};
pub use observer::ConnectionStatusListenerId;

use observer::{ListenerCallback, StatusPublisher, StatusSnapshot};
use tauri::plugin::TauriPlugin;
use tauri::{Emitter, Manager, Runtime};
use tracing::{debug, warn};

/// The event that tells the frontend that the connection status changed. Its
/// payload is a [`StatusSnapshot`].
const CONNECTION_STATUS_CHANGED_EVENT: &str = "connectivity://connection-status-changed";

/// Provides connectivity detection for the current platform.
///
/// This is the Tauri-managed wrapper around the standalone `connectivity`
/// crate's desktop detection APIs.
#[cfg(desktop)]
pub struct Connectivity {
   publisher: Arc<StatusPublisher>,
   observer: observer::DesktopObserver,
}

#[cfg(mobile)]
pub struct Connectivity<R: Runtime> {
   publisher: Arc<StatusPublisher>,
   mobile: mobile::Connectivity<R>,
}

#[cfg(desktop)]
impl Connectivity {
   fn new(publisher: Arc<StatusPublisher>, observer: observer::DesktopObserver) -> Self {
      Self {
         publisher,
         observer,
      }
   }

   /// Returns the current network connection status.
   ///
   /// On macOS, a call made before the platform's first network path update
   /// returns [`Error::NotYetKnown`]. A listener registered with
   /// [`Self::on_connection_status_changed`] receives the status once it is
   /// known.
   pub fn connection_status(&self) -> Result<ConnectionStatus> {
      debug!("querying connectivity status from plugin state");
      connectivity::connection_status()
   }

   /// Calls `handler` with the current connection status and then each time
   /// it changes, until [`Self::remove_connection_status_listener`] removes it.
   ///
   /// The first call reports the current status as soon as it is known. On
   /// macOS right after start, that is when the platform reports the first
   /// status. Later calls report only a status that differs from the previous
   /// one in any field.
   ///
   /// Handlers run on the plugin's delivery thread, one change at a time, and
   /// never inside this call, so the caller can hold locks the handler takes.
   /// The first call can happen before this returns. A slow handler delays
   /// later changes for every listener, so keep it short. Starting the platform
   /// watcher the first time can block briefly.
   ///
   /// # Errors
   ///
   /// Returns [`Error::Unsupported`] on platforms without a backend, or
   /// [`Error::DetectionFailed`] when the platform change watcher cannot start.
   pub fn on_connection_status_changed<F>(&self, handler: F) -> Result<ConnectionStatusListenerId>
   where
      F: Fn(&ConnectionStatus) + Send + Sync + 'static,
   {
      self.observer.add_listener(status_listener(handler))
   }

   /// Unregisters a listener added with [`Self::on_connection_status_changed`].
   /// Returns `false` when `id` is not registered.
   ///
   /// A change that is already being delivered can still reach the handler
   /// once.
   pub fn remove_connection_status_listener(&self, id: ConnectionStatusListenerId) -> bool {
      self.publisher.remove_listener(id)
   }

   /// Starts watching for changes and returns the current status with its
   /// sequence number, or [`None`] when the platform has not reported one yet.
   pub(crate) fn observe(&self) -> Result<Option<StatusSnapshot>> {
      self
         .observer
         .prepare_subscriber()
         .inspect_err(|error| warn!(%error, "failed to start observing connection status"))?;
      Ok(self.publisher.snapshot())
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
   /// returns [`Error::NotYetKnown`]. A listener registered with
   /// [`Self::on_connection_status_changed`] receives the status once it is
   /// known.
   pub fn connection_status(&self) -> Result<ConnectionStatus> {
      debug!("querying mobile connectivity status from plugin state");
      self.mobile.connection_status()
   }

   /// Calls `handler` with the current connection status and then each time
   /// it changes, until [`Self::remove_connection_status_listener`] removes it.
   ///
   /// The first call reports the status known when the listener registers.
   /// When none is known yet, for example on iOS right after start, the first
   /// call comes with the first status the native observer reports. Later
   /// calls report only a status that differs from the previous one in any
   /// field.
   ///
   /// Handlers run on the plugin's delivery thread, one change at a time, and
   /// never inside this call, so the caller can hold locks the handler takes.
   /// The first call can happen before this returns. A slow handler delays
   /// later changes for every listener, so keep it short. Starting the native
   /// observer the first time waits for the native bridge.
   ///
   /// # Errors
   ///
   /// Returns [`Error::DetectionFailed`] when the native observer cannot start.
   pub fn on_connection_status_changed<F>(&self, handler: F) -> Result<ConnectionStatusListenerId>
   where
      F: Fn(&ConnectionStatus) + Send + Sync + 'static,
   {
      self.mobile.ensure_observing(&self.publisher)?;
      Ok(self.publisher.add_listener(status_listener(handler)))
   }

   /// Unregisters a listener added with [`Self::on_connection_status_changed`].
   /// Returns `false` when `id` is not registered.
   ///
   /// A change that is already being delivered can still reach the handler
   /// once.
   pub fn remove_connection_status_listener(&self, id: ConnectionStatusListenerId) -> bool {
      self.publisher.remove_listener(id)
   }

   /// Starts the native observer and returns the current status with its
   /// sequence number, or [`None`] when the platform has not reported one yet.
   pub(crate) fn observe(&self) -> Result<Option<StatusSnapshot>> {
      self
         .mobile
         .ensure_observing(&self.publisher)
         .inspect_err(|error| warn!(%error, "failed to start observing connection status"))?;
      Ok(self.publisher.snapshot())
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
      self.mobile.supported_connection_types()
   }
}

/// Wraps a public handler, which receives only the status, as a publisher
/// listener.
fn status_listener<F>(handler: F) -> Box<ListenerCallback>
where
   F: Fn(&ConnectionStatus) + Send + Sync + 'static,
{
   Box::new(move |snapshot: &StatusSnapshot| {
      handler(&snapshot.status);
   })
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
         commands::supported_connection_types,
         commands::observe_connection_status
      ])
      .setup(|app, _api| {
         debug!("registering connectivity plugin state");

         let publisher = Arc::new(StatusPublisher::new()?);
         let emitter = app.clone();

         // Forwards every change to the frontend, which gets the current status
         // from `observe_connection_status`.
         publisher.add_listener(Box::new(move |snapshot: &StatusSnapshot| {
            if let Err(error) = emitter.emit(CONNECTION_STATUS_CHANGED_EVENT, snapshot) {
               warn!(%error, "failed to emit a connection status change");
            }
         }));

         #[cfg(desktop)]
         app.manage(Connectivity::new(
            Arc::clone(&publisher),
            observer::DesktopObserver::new(publisher),
         ));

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
            let mobile = mobile::init(app, _api)?;
            app.manage(Connectivity { publisher, mobile });
         }
         Ok(())
      })
      .build()
}

#[cfg(test)]
mod tests {
   use super::*;
   #[cfg(desktop)]
   use std::sync::mpsc;
   #[cfg(desktop)]
   use std::time::Duration;

   #[cfg(desktop)]
   #[test]
   fn a_handler_gets_the_observed_status_until_it_is_removed() {
      let publisher = Arc::new(StatusPublisher::new().unwrap());
      let observer = observer::DesktopObserver::with_platform(
         Arc::clone(&publisher),
         Arc::new(|| Ok(ConnectionStatus::disconnected())),
         Box::new(|_| Ok(Box::new(()))),
         Duration::from_secs(3600),
      );
      let connectivity = Connectivity::new(publisher, observer);
      let (sender, received) = mpsc::channel();

      let observed = connectivity.observe().unwrap().unwrap();
      let id = connectivity
         .on_connection_status_changed(move |status| {
            let _ = sender.send(status.clone());
         })
         .unwrap();

      assert_eq!(observed.sequence, 1);
      assert_eq!(
         received.recv_timeout(Duration::from_secs(5)),
         Ok(observed.status)
      );
      assert!(connectivity.remove_connection_status_listener(id));
      // Removing the handler drops it, and so the sender.
      assert_eq!(
         received.recv_timeout(Duration::from_secs(5)),
         Err(mpsc::RecvTimeoutError::Disconnected)
      );
   }

   // On Windows, a test executable that builds an app loads only with a Common
   // Controls manifest, which this crate does not embed.
   #[cfg(all(desktop, not(target_os = "windows")))]
   #[test]
   fn a_published_change_is_emitted_with_its_sequence() {
      use tauri::Listener;

      let app = tauri::test::mock_builder()
         .plugin(init())
         .build(tauri::test::mock_context(tauri::test::noop_assets()))
         .unwrap();
      let (sender, payloads) = mpsc::channel();

      app.listen_any(CONNECTION_STATUS_CHANGED_EVENT, move |event| {
         let _ = sender.send(event.payload().to_owned());
      });

      let publisher = &app.connectivity().publisher;

      publisher.publish(publisher.begin_read(), ConnectionStatus::disconnected());

      assert_eq!(
         payloads.recv_timeout(Duration::from_secs(5)).unwrap(),
         serde_json::to_string(&publisher.snapshot().unwrap()).unwrap()
      );
   }

   #[test]
   fn the_guest_js_listens_for_the_change_event() {
      let guest_js = include_str!("../guest-js/index.ts");

      assert!(guest_js.contains(CONNECTION_STATUS_CHANGED_EVENT));
   }
}
