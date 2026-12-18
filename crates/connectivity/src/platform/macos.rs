use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, RwLock};

use block2::{Block, RcBlock};
use dispatch2::{DispatchQueue, DispatchRetained};
use tracing::warn;

use super::ChangeCallback;
use crate::error::{Error, Result};
use crate::types::{ConnectionStatus, ConnectionType, ConnectionTypes};

// Values mirror Apple's `nw_path_status_t` and `nw_interface_type_t` enums
// from the Network framework headers.
const NW_PATH_STATUS_SATISFIED: i32 = 1;
const NW_INTERFACE_TYPE_WIFI: i32 = 1;
const NW_INTERFACE_TYPE_CELLULAR: i32 = 2;
const NW_INTERFACE_TYPE_WIRED: i32 = 3;

type NwPath = *mut c_void;
type NwPathMonitor = *mut c_void;
type NwInterface = *mut c_void;

#[link(name = "Network", kind = "framework")]
unsafe extern "C" {
   fn nw_path_monitor_create() -> NwPathMonitor;
   fn nw_path_monitor_set_queue(monitor: NwPathMonitor, queue: &DispatchQueue);
   fn nw_path_monitor_set_update_handler(
      monitor: NwPathMonitor,
      update_handler: &Block<dyn Fn(NwPath)>,
   );
   fn nw_path_monitor_start(monitor: NwPathMonitor);
   fn nw_path_get_status(path: NwPath) -> i32;
   fn nw_path_is_expensive(path: NwPath) -> bool;
   fn nw_path_is_constrained(path: NwPath) -> bool;
   fn nw_path_enumerate_interfaces(
      path: NwPath,
      enumerate_block: &Block<dyn Fn(NwInterface) -> u8>,
   );
   fn nw_interface_get_type(interface: NwInterface) -> i32;
}

// The monitor is a process-lifetime singleton stored in this `OnceLock`. It is
// intentionally never cancelled or dropped: it lives until the process exits,
// at which point the OS reclaims its resources.
static MONITOR: OnceLock<Option<MacosConnectivityMonitor>> = OnceLock::new();

// The callbacks of every live `ConnectionWatcher`, called by the monitor's
// update handler.
static CHANGE_LISTENERS: ChangeListeners = ChangeListeners::new();

struct MacosConnectivityMonitor {
   _monitor: NwPathMonitor,
   _queue: DispatchRetained<DispatchQueue>,
   _handler: RcBlock<dyn Fn(NwPath)>,
   cache: Arc<ConnectivityCache>,
}

/// The latest reported path, or [`None`] before the first update.
///
/// Each update replaces the whole value, so a poisoned lock still holds a
/// complete one and is recovered rather than treated as an error.
type ConnectivityCache = RwLock<Option<CachedConnectivity>>;

/// Snapshot of the connectivity state derived from the latest reported path.
#[derive(Clone)]
struct CachedConnectivity {
   status: ConnectionStatus,
   supported_types: Vec<ConnectionType>,
}

// SAFETY: Rust code only ever reads `cache` (already `Send + Sync`); the
// remaining fields are only used by the Network framework on its own queue,
// and the value lives in a static so it is never dropped.
unsafe impl Send for MacosConnectivityMonitor {}
unsafe impl Sync for MacosConnectivityMonitor {}

/// Returns the connection status last reported by the path monitor.
///
/// The monitor delivers path updates asynchronously on its dispatch queue,
/// starting with an initial update shortly after `nw_path_monitor_start`.
/// Until that first update lands, the cache is empty and this returns
/// [`Error::NotYetKnown`]; watchers are notified once the update is stored.
/// Either way, re-check at the decision point rather than relying on earlier results.
pub(crate) fn connection_status() -> Result<ConnectionStatus> {
   let monitor = MONITOR.get_or_init(create_monitor);

   monitor
      .as_ref()
      .ok_or_else(monitor_creation_failed)?
      .current_status()
}

/// Returns the supported transport classes of the last reported path.
///
/// Until the first path update lands, the cache is empty and this returns
/// [`Error::SupportedConnectionTypesNotYetKnown`].
pub(crate) fn supported_connection_types() -> Result<Vec<ConnectionType>> {
   let monitor = MONITOR.get_or_init(create_monitor);

   monitor
      .as_ref()
      .ok_or_else(|| Error::SupportedConnectionTypesDetectionFailed {
         message: String::from("failed to create macOS path monitor"),
         code: None,
      })?
      .supported_connection_types()
}

fn monitor_creation_failed() -> Error {
   Error::DetectionFailed {
      message: String::from("failed to create macOS path monitor"),
      code: None,
   }
}

fn create_monitor() -> Option<MacosConnectivityMonitor> {
   let monitor = unsafe { nw_path_monitor_create() };
   if monitor.is_null() {
      warn!("failed to create macOS path monitor");
      return None;
   }

   let queue = DispatchQueue::new("tauri.plugin.connectivity.path", None);
   let cache = Arc::new(ConnectivityCache::new(None));
   let handler_cache = Arc::clone(&cache);
   let handler = RcBlock::new(move |path: NwPath| {
      store_connectivity(&handler_cache, read_connectivity(path));

      // Notify only once the write lock is released, so a read made from a
      // callback, or after it, returns this update.
      CHANGE_LISTENERS.notify();
   });

   unsafe {
      nw_path_monitor_set_queue(monitor, &queue);
      nw_path_monitor_set_update_handler(monitor, &handler);
      nw_path_monitor_start(monitor);
   }

   Some(MacosConnectivityMonitor {
      _monitor: monitor,
      _queue: queue,
      _handler: handler,
      cache,
   })
}

impl MacosConnectivityMonitor {
   fn current_status(&self) -> Result<ConnectionStatus> {
      cached_status(read_cache(&self.cache))
   }

   fn supported_connection_types(&self) -> Result<Vec<ConnectionType>> {
      cached_supported_types(read_cache(&self.cache))
   }
}

fn store_connectivity(cache: &ConnectivityCache, connectivity: CachedConnectivity) {
   *cache.write().unwrap_or_else(PoisonError::into_inner) = Some(connectivity);
}

fn read_cache(cache: &ConnectivityCache) -> Option<CachedConnectivity> {
   cache.read().unwrap_or_else(PoisonError::into_inner).clone()
}

fn cached_status(cache: Option<CachedConnectivity>) -> Result<ConnectionStatus> {
   cache.map(|cache| cache.status).ok_or(Error::NotYetKnown)
}

fn cached_supported_types(cache: Option<CachedConnectivity>) -> Result<Vec<ConnectionType>> {
   cache
      .map(|cache| cache.supported_types)
      .ok_or(Error::SupportedConnectionTypesNotYetKnown)
}

/// Other interface types (loopback, `nw_interface_type_other`) intentionally
/// map to `Unknown`: the plugin only distinguishes transports callers can act on.
fn map_interface_type(interface_type: i32) -> ConnectionType {
   match interface_type {
      NW_INTERFACE_TYPE_WIFI => ConnectionType::Wifi,
      NW_INTERFACE_TYPE_WIRED => ConnectionType::Ethernet,
      NW_INTERFACE_TYPE_CELLULAR => ConnectionType::Cellular,
      _ => ConnectionType::Unknown,
   }
}

#[derive(Default)]
struct ResolvedConnectionTypes {
   primary: Option<ConnectionType>,
   supported: ConnectionTypes,
}

impl ResolvedConnectionTypes {
   fn record(&mut self, connection_type: ConnectionType) {
      if self.primary.is_none() {
         self.primary = Some(connection_type);
      }

      self.supported.insert(connection_type);
   }

   fn into_parts(self) -> (ConnectionType, Vec<ConnectionType>) {
      (
         self.primary.unwrap_or(ConnectionType::Unknown),
         self.supported.into_vec(),
      )
   }
}

fn resolve_connection_types(path: NwPath) -> (ConnectionType, Vec<ConnectionType>) {
   // Enumeration is synchronous, but the block must be `'static`, so the value
   // is shared back out through an `Arc`. The lock can only be poisoned by a
   // panic while held, which cannot happen here, so poison is recovered rather
   // than treated as an error.
   let resolved_types = Arc::new(Mutex::new(ResolvedConnectionTypes {
      primary: None,
      supported: ConnectionTypes::new(),
   }));
   let resolved_types_for_block = Arc::clone(&resolved_types);
   let block = RcBlock::new(move |interface: NwInterface| -> u8 {
      let connection_type = map_interface_type(unsafe { nw_interface_get_type(interface) });
      let mut resolved_types = resolved_types_for_block
         .lock()
         .unwrap_or_else(|poisoned| poisoned.into_inner());

      // Path interfaces are enumerated in order of preference, so the first
      // interface is the OS-selected primary transport.
      resolved_types.record(connection_type);

      1
   });

   unsafe {
      nw_path_enumerate_interfaces(path, &block);
   }

   let mut resolved_types = resolved_types
      .lock()
      .unwrap_or_else(|poisoned| poisoned.into_inner());

   std::mem::take(&mut *resolved_types).into_parts()
}

/// Apple reports path availability, not whether a specific request will succeed.
///
/// We only treat `nw_path_status_satisfied` as `connected = true`, because that
/// is the state where the path is currently usable for sending and receiving
/// data.
///
/// We still treat `nw_path_status_satisfiable` as disconnected. Apple describes
/// that state as a path that is not currently available, even though a future
/// connection attempt may activate it.
///
/// References:
/// - `nw_path_status_satisfied`: <https://developer.apple.com/documentation/network/nw_path_status_satisfied>
/// - `nw_path_status_satisfiable`: <https://developer.apple.com/documentation/network/nw_path_status_satisfiable>
/// - `nw_path_status_t`: <https://developer.apple.com/documentation/network/nw_path_status_t>
fn is_connected_status(status: i32) -> bool {
   status == NW_PATH_STATUS_SATISFIED
}

fn read_connectivity(path: NwPath) -> CachedConnectivity {
   let connected = is_connected_status(unsafe { nw_path_get_status(path) });
   if !connected {
      return CachedConnectivity {
         status: assemble_status(false, false, false, ConnectionType::Unknown),
         supported_types: Vec::new(),
      };
   }

   let metered = unsafe { nw_path_is_expensive(path) };
   let constrained = unsafe { nw_path_is_constrained(path) };
   let (connection_type, supported_types) = resolve_connection_types(path);

   CachedConnectivity {
      status: assemble_status(true, metered, constrained, connection_type),
      supported_types,
   }
}

fn assemble_status(
   connected: bool,
   metered: bool,
   constrained: bool,
   connection_type: ConnectionType,
) -> ConnectionStatus {
   if !connected {
      return ConnectionStatus::disconnected();
   }

   ConnectionStatus {
      connected: true,
      metered: Some(metered),
      constrained: Some(constrained),
      captive_portal: None,
      connection_type,
   }
}

/// Keeps a callback registered with the path monitor's update handler.
pub(crate) struct ConnectionWatcher {
   _registration: ChangeRegistration<'static>,
}

/// Calls `on_change` after each path update until the watcher is dropped.
///
/// Starts the path monitor when nothing has started it yet. Every update
/// notifies, including the first one after the monitor starts, which fills the
/// cache that [`connection_status`] reads.
pub(crate) fn watch_connection_changes(on_change: ChangeCallback) -> Result<ConnectionWatcher> {
   let registration = register_then_start(&CHANGE_LISTENERS, on_change, || {
      MONITOR.get_or_init(create_monitor).is_some()
   })?;

   Ok(ConnectionWatcher {
      _registration: registration,
   })
}

/// Registers `on_change`, then calls `start_monitor`, which returns whether
/// the monitor is running.
///
/// Registering first means an update that arrives while the monitor starts
/// still reaches `on_change`. The registration is removed when the monitor
/// cannot start.
fn register_then_start<'a>(
   listeners: &'a ChangeListeners,
   on_change: ChangeCallback,
   start_monitor: impl FnOnce() -> bool,
) -> Result<ChangeRegistration<'a>> {
   let registration = listeners.register(on_change);

   if !start_monitor() {
      return Err(monitor_creation_failed());
   }

   Ok(registration)
}

/// Callbacks to run after each path update, in registration order.
struct ChangeListeners {
   state: Mutex<ListenerState>,
}

struct ListenerState {
   next_id: u64,
   callbacks: Vec<(u64, ChangeCallback)>,
}

impl ChangeListeners {
   const fn new() -> Self {
      Self {
         state: Mutex::new(ListenerState {
            next_id: 0,
            callbacks: Vec::new(),
         }),
      }
   }

   /// Registers `callback` until the returned registration is dropped.
   fn register(&self, callback: ChangeCallback) -> ChangeRegistration<'_> {
      let mut state = self.lock();

      state.next_id += 1;

      let id = state.next_id;

      state.callbacks.push((id, callback));

      ChangeRegistration {
         listeners: self,
         id,
      }
   }

   fn unregister(&self, id: u64) {
      let removed = {
         let mut state = self.lock();
         let index = state
            .callbacks
            .iter()
            .position(|(registered_id, _)| *registered_id == id);

         index.map(|index| state.callbacks.remove(index))
      };

      // Dropped outside the lock: the callback can own another watcher, whose
      // drop takes the lock too.
      drop(removed);
   }

   /// Calls every registered callback.
   ///
   /// The callbacks run outside the lock, so one can register or drop a
   /// watcher without deadlocking. A callback unregistered while this runs can
   /// still be called once.
   fn notify(&self) {
      let callbacks: Vec<ChangeCallback> = self
         .lock()
         .callbacks
         .iter()
         .map(|(_, callback)| Arc::clone(callback))
         .collect();

      for callback in callbacks {
         // A panic must neither unwind into the dispatch queue nor skip the
         // remaining callbacks.
         if catch_unwind(AssertUnwindSafe(move || callback())).is_err() {
            warn!("a connection change callback panicked");
         }
      }
   }

   fn lock(&self) -> MutexGuard<'_, ListenerState> {
      // No callback runs while the lock is held, so the state is consistent
      // even when the lock is poisoned.
      self.state.lock().unwrap_or_else(PoisonError::into_inner)
   }
}

/// Unregisters its callback when dropped.
struct ChangeRegistration<'a> {
   listeners: &'a ChangeListeners,
   id: u64,
}

impl Drop for ChangeRegistration<'_> {
   fn drop(&mut self) {
      self.listeners.unregister(self.id);
   }
}

#[cfg(test)]
mod tests {
   use super::*;
   use rstest::rstest;
   use std::sync::mpsc;
   use std::thread;
   use std::time::Duration;

   // Members of Apple's `nw_path_status_t` and `nw_interface_type_t` enums
   // that only the tests use.
   const NW_PATH_STATUS_INVALID: i32 = 0;
   const NW_PATH_STATUS_UNSATISFIED: i32 = 2;
   const NW_PATH_STATUS_SATISFIABLE: i32 = 3;
   const NW_INTERFACE_TYPE_OTHER: i32 = 0;
   const NW_INTERFACE_TYPE_LOOPBACK: i32 = 4;

   #[rstest]
   #[case::wifi(NW_INTERFACE_TYPE_WIFI, ConnectionType::Wifi)]
   #[case::wired(NW_INTERFACE_TYPE_WIRED, ConnectionType::Ethernet)]
   #[case::cellular(NW_INTERFACE_TYPE_CELLULAR, ConnectionType::Cellular)]
   #[case::other(NW_INTERFACE_TYPE_OTHER, ConnectionType::Unknown)]
   #[case::loopback(NW_INTERFACE_TYPE_LOOPBACK, ConnectionType::Unknown)]
   fn maps_interface_type_to_connection_type(
      #[case] interface_type: i32,
      #[case] expected: ConnectionType,
   ) {
      assert_eq!(map_interface_type(interface_type), expected);
   }

   #[test]
   fn disconnected_status_has_unknown_connection_type() {
      assert_eq!(
         ConnectionStatus::disconnected().connection_type,
         ConnectionType::Unknown
      );
   }

   fn wifi_connectivity() -> CachedConnectivity {
      CachedConnectivity {
         status: assemble_status(true, false, false, ConnectionType::Wifi),
         supported_types: vec![ConnectionType::Wifi, ConnectionType::Ethernet],
      }
   }

   #[test]
   fn missing_cached_status_is_not_yet_known() {
      assert!(matches!(cached_status(None), Err(Error::NotYetKnown)));
   }

   #[test]
   fn missing_cached_supported_types_are_not_yet_known() {
      assert!(matches!(
         cached_supported_types(None),
         Err(Error::SupportedConnectionTypesNotYetKnown)
      ));
   }

   #[test]
   fn cached_status_returns_cached_status() {
      assert_eq!(
         cached_status(Some(wifi_connectivity())).unwrap(),
         wifi_connectivity().status
      );
   }

   #[test]
   fn cached_supported_types_returns_cached_inventory() {
      assert_eq!(
         cached_supported_types(Some(wifi_connectivity())).unwrap(),
         vec![ConnectionType::Wifi, ConnectionType::Ethernet]
      );
   }

   #[test]
   fn a_poisoned_cache_still_stores_and_returns_the_latest_path() {
      let cache = Arc::new(ConnectivityCache::new(None));
      let poisoner = Arc::clone(&cache);

      let _ = std::thread::spawn(move || {
         let _guard = poisoner.write().unwrap();
         panic!("poison the cache");
      })
      .join();

      assert!(cache.is_poisoned());
      store_connectivity(&cache, wifi_connectivity());
      assert_eq!(
         cached_status(read_cache(&cache)).unwrap(),
         wifi_connectivity().status
      );
   }

   #[rstest]
   #[case::first_type_is_preserved_as_primary(
      &[ConnectionType::Ethernet, ConnectionType::Wifi],
      (ConnectionType::Ethernet, vec![ConnectionType::Wifi, ConnectionType::Ethernet])
   )]
   #[case::unknown_primary_is_kept_but_omitted_from_supported(
      &[ConnectionType::Unknown, ConnectionType::Wifi],
      (ConnectionType::Unknown, vec![ConnectionType::Wifi])
   )]
   #[case::empty_uses_defaults(&[], (ConnectionType::Unknown, Vec::new()))]
   fn resolved_connection_types_reports_primary_and_supported_types(
      #[case] recorded_types: &[ConnectionType],
      #[case] expected: (ConnectionType, Vec<ConnectionType>),
   ) {
      let mut resolved_types = ResolvedConnectionTypes::default();

      for &connection_type in recorded_types {
         resolved_types.record(connection_type);
      }

      assert_eq!(resolved_types.into_parts(), expected);
   }

   #[test]
   fn resolved_connection_types_accumulates_and_deduplicates_supported_types() {
      let mut resolved_types = ResolvedConnectionTypes::default();

      resolved_types.record(ConnectionType::Ethernet);
      resolved_types.record(ConnectionType::Wifi);
      resolved_types.record(ConnectionType::Ethernet);

      let (_, supported_types) = resolved_types.into_parts();

      assert_eq!(
         supported_types,
         vec![ConnectionType::Wifi, ConnectionType::Ethernet]
      );
   }

   #[test]
   fn disconnected_assembled_status_uses_disconnected_defaults() {
      assert_eq!(
         assemble_status(false, true, true, ConnectionType::Wifi),
         ConnectionStatus::disconnected()
      );
   }

   #[test]
   fn connected_assembled_status_preserves_policy_flags_and_connection_type() {
      assert_eq!(
         assemble_status(true, true, true, ConnectionType::Cellular),
         ConnectionStatus {
            connected: true,
            metered: Some(true),
            constrained: Some(true),
            captive_portal: None,
            connection_type: ConnectionType::Cellular,
         }
      );
   }

   #[rstest]
   #[case::satisfied(NW_PATH_STATUS_SATISFIED, true)]
   #[case::invalid(NW_PATH_STATUS_INVALID, false)]
   #[case::unsatisfied(NW_PATH_STATUS_UNSATISFIED, false)]
   #[case::satisfiable(NW_PATH_STATUS_SATISFIABLE, false)]
   #[case::i32_min(i32::MIN, false)]
   #[case::i32_max(i32::MAX, false)]
   fn only_satisfied_status_is_connected(#[case] status: i32, #[case] expected: bool) {
      assert_eq!(is_connected_status(status), expected);
   }

   type Calls = Arc<Mutex<Vec<usize>>>;

   /// Returns a callback that appends `label` to `calls` each time it runs.
   fn recorder(calls: &Calls, label: usize) -> ChangeCallback {
      let calls = Arc::clone(calls);

      Arc::new(move || calls.lock().unwrap().push(label))
   }

   fn recorded(calls: &Calls) -> Vec<usize> {
      calls.lock().unwrap().clone()
   }

   #[rstest]
   #[case::all_registered(&[], vec![1, 2, 3])]
   #[case::first_dropped(&[1], vec![2, 3])]
   #[case::middle_dropped(&[2], vec![1, 3])]
   #[case::last_dropped(&[3], vec![1, 2])]
   #[case::all_dropped(&[1, 2, 3], Vec::new())]
   fn notifies_registered_callbacks_in_registration_order(
      #[case] dropped: &[usize],
      #[case] expected: Vec<usize>,
   ) {
      let listeners = ChangeListeners::new();
      let calls = Calls::default();
      let mut registrations: Vec<_> = (1..=3)
         .map(|label| Some(listeners.register(recorder(&calls, label))))
         .collect();

      for &label in dropped {
         drop(registrations[label - 1].take());
      }

      listeners.notify();

      assert_eq!(recorded(&calls), expected);
   }

   #[test]
   fn notifies_each_update_until_the_registration_is_dropped() {
      let listeners = ChangeListeners::new();
      let calls = Calls::default();
      let registration = listeners.register(recorder(&calls, 1));

      listeners.notify();
      listeners.notify();
      drop(registration);
      listeners.notify();

      assert_eq!(recorded(&calls), vec![1, 1]);
   }

   #[test]
   fn a_callback_can_drop_its_own_registration() {
      static LISTENERS: ChangeListeners = ChangeListeners::new();

      let calls = Calls::default();
      let own_registration = Arc::new(Mutex::new(None));
      let callback_registration = Arc::clone(&own_registration);
      let callback_calls = recorder(&calls, 1);

      *own_registration.lock().unwrap() = Some(LISTENERS.register(Arc::new(move || {
         callback_calls();
         drop(callback_registration.lock().unwrap().take());
      })));
      let (notified, has_notified) = mpsc::channel();

      // On another thread, so a deadlock fails the test instead of hanging it.
      thread::spawn(move || {
         LISTENERS.notify();
         LISTENERS.notify();
         notified.send(()).unwrap();
      });

      assert!(has_notified.recv_timeout(Duration::from_secs(5)).is_ok());
      assert_eq!(recorded(&calls), vec![1]);
   }

   #[test]
   fn a_callback_can_own_another_registration() {
      static LISTENERS: ChangeListeners = ChangeListeners::new();

      let inner = LISTENERS.register(Arc::new(|| {}));
      let outer = LISTENERS.register(Arc::new(move || {
         let _ = &inner;
      }));
      let (dropped, has_dropped) = mpsc::channel();

      // On another thread, so a deadlock fails the test instead of hanging it.
      thread::spawn(move || {
         drop(outer);
         dropped.send(()).unwrap();
      });

      assert!(has_dropped.recv_timeout(Duration::from_secs(5)).is_ok());
   }

   #[test]
   fn a_panicking_callback_does_not_stop_the_others() {
      let listeners = ChangeListeners::new();
      let calls = Calls::default();
      let _panicking = listeners.register(Arc::new(|| panic!("callback failure")));
      let _recording = listeners.register(recorder(&calls, 1));

      listeners.notify();

      assert_eq!(recorded(&calls), vec![1]);
   }

   #[test]
   fn an_update_while_the_monitor_starts_reaches_the_callback() {
      let listeners = ChangeListeners::new();
      let calls = Calls::default();

      let registration = register_then_start(&listeners, recorder(&calls, 1), || {
         listeners.notify();
         true
      });

      assert!(registration.is_ok());
      assert_eq!(recorded(&calls), vec![1]);
   }

   #[test]
   fn a_monitor_that_cannot_start_leaves_no_callback_registered() {
      let listeners = ChangeListeners::new();
      let calls = Calls::default();

      let registration = register_then_start(&listeners, recorder(&calls, 1), || false);

      assert!(matches!(registration, Err(Error::DetectionFailed { .. })));
      listeners.notify();
      assert!(recorded(&calls).is_empty());
   }
}
