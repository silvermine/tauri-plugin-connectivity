use std::fs;
use std::future::{Future, pending, poll_fn};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::pin::{Pin, pin};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, mpsc};
use std::task::Poll;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use futures_core::Stream;
use tracing::{debug, warn};
use zbus::connection::Builder as ConnectionBuilder;
use zbus::fdo::{DBusProxy, PropertiesChanged};
use zbus::message::Type as MessageType;
use zbus::names::BusName;
use zbus::proxy::Builder as ProxyBuilder;
use zbus::proxy::CacheProperties;
use zbus::{
   Connection, MatchRule, Message, MessageStream, ObjectPath, OwnedMatchRule, OwnedObjectPath,
   Proxy,
};
use zruntime::{Event, SharedRuntime};

use super::ChangeCallback;
use crate::error::{Error, Result};
use crate::types::{ConnectionStatus, ConnectionType, ConnectionTypes};

// These local D-Bus calls read cached service state and normally complete within
// milliseconds. Bound each call so a stalled service cannot occupy the blocking
// thread for long before the query uses its fallback. This does not bound the
// initial socket connect/Hello handshake or the total Linux status query.
const DBUS_METHOD_TIMEOUT: Duration = Duration::from_millis(500);

const DBUS_SERVICE: &str = "org.freedesktop.DBus";
const DBUS_PROPERTIES_INTERFACE: &str = "org.freedesktop.DBus.Properties";

// The passive fallback has no change signal, so while NetworkManager is absent
// or does not answer, the change watcher asks for a re-read at this interval,
// and retries an unavailable system bus at the same pace. It also asks for one
// re-read this long after it subscribes or the last NetworkManager status
// signal or owner change since. A re-read opens a new system-bus connection and
// makes a few calls, or only reads a few small /proc and sysfs files when there
// is no bus. Default routes rarely change on systems without NetworkManager, so
// 5 s keeps a missed change short-lived while waking the process 12 times a
// minute.
const FALLBACK_CHECK_INTERVAL: Duration = Duration::from_secs(5);

// The change watcher's first delay before reconnecting after its bus
// connection ends. The delay doubles, up to `FALLBACK_CHECK_INTERVAL`, while
// each new connection ends before that interval has passed.
const MIN_RECONNECT_DELAY: Duration = Duration::from_millis(250);

// The root NetworkManager properties that `connection_status` reads. The root
// `Metered` mirrors the `Metered` of the primary connection's device, which is
// where `connection_status` reads it. `ConnectivityCheckEnabled` decides whether
// a `FULL` or `LIMITED` `Connectivity` rules out a captive portal, and can change
// while `Connectivity` stays the same. Changes of other root properties, such as
// `ActiveConnections` or `Devices`, are frequent while a connection activates
// and are followed by a change of one of these when the status moves, so they
// are ignored to avoid a full re-read for each.
const NETWORK_MANAGER_STATUS_PROPERTIES: [&str; 5] = [
   "Connectivity",
   "ConnectivityCheckEnabled",
   "State",
   "PrimaryConnection",
   "Metered",
];

// NetworkManager exposes cached root properties for connection state. We read
// `Connectivity` instead of calling `CheckConnectivity()` because that method
// can issue a connectivity probe.
// https://networkmanager.pages.freedesktop.org/NetworkManager/NetworkManager/gdbus-org.freedesktop.NetworkManager.html
const NETWORK_MANAGER_SERVICE: &str = "org.freedesktop.NetworkManager";
const NETWORK_MANAGER_PATH: &str = "/org/freedesktop/NetworkManager";
const NETWORK_MANAGER_INTERFACE: &str = "org.freedesktop.NetworkManager";

// The primary active connection points at the NetworkManager devices that carry
// it; device properties provide transport, metered state, and the ModemManager
// object path for modem devices.
// https://networkmanager.pages.freedesktop.org/NetworkManager/NetworkManager/gdbus-org.freedesktop.NetworkManager.Connection.Active.html
// https://www.networkmanager.dev/docs/api/latest/gdbus-org.freedesktop.NetworkManager.Device.html
const NETWORK_MANAGER_ACTIVE_CONNECTION_INTERFACE: &str =
   "org.freedesktop.NetworkManager.Connection.Active";
const NETWORK_MANAGER_DEVICE_INTERFACE: &str = "org.freedesktop.NetworkManager.Device";

// ModemManager is only used for cellular roaming. A missing service or 3GPP
// interface, an unknown registration state, and read errors leave the roaming
// signal unknown.
// https://www.freedesktop.org/software/ModemManager/api/latest/gdbus-org.freedesktop.ModemManager1.Modem.Modem3gpp.html
const MODEM_MANAGER_SERVICE: &str = "org.freedesktop.ModemManager1";
const MODEM_MANAGER_MODEM_PREFIX: &str = "/org/freedesktop/ModemManager1/Modem/";
const MODEM_MANAGER_3GPP_INTERFACE: &str = "org.freedesktop.ModemManager1.Modem.Modem3gpp";

// NetworkManager D-Bus enum values
// https://networkmanager.pages.freedesktop.org/NetworkManager/NetworkManager/nm-dbus-types.html
const NM_CONNECTIVITY_NONE: u32 = 1;
const NM_CONNECTIVITY_PORTAL: u32 = 2;
const NM_CONNECTIVITY_LIMITED: u32 = 3;
const NM_CONNECTIVITY_FULL: u32 = 4;

const NM_STATE_CONNECTED_GLOBAL: u32 = 70;

const NM_DEVICE_TYPE_ETHERNET: u32 = 1;
const NM_DEVICE_TYPE_WIFI: u32 = 2;
const NM_DEVICE_TYPE_MODEM: u32 = 8;

const NM_METERED_UNKNOWN: u32 = 0;
const NM_METERED_YES: u32 = 1;
const NM_METERED_NO: u32 = 2;
const NM_METERED_GUESS_YES: u32 = 3;
const NM_METERED_GUESS_NO: u32 = 4;

const MM_MODEM_3GPP_REGISTRATION_STATE_UNKNOWN: u32 = 4;
const MM_MODEM_3GPP_REGISTRATION_STATE_ROAMING: u32 = 5;
const MM_MODEM_3GPP_REGISTRATION_STATE_ROAMING_SMS_ONLY: u32 = 7;
const MM_MODEM_3GPP_REGISTRATION_STATE_ROAMING_CSFB_NOT_PREFERRED: u32 = 10;
const MM_MODEM_3GPP_REGISTRATION_STATE_ATTACHED_RLOS: u32 = 11;

// Passive fallback inputs. This path intentionally avoids DNS, ping, HTTP, or
// any other active reachability probe.
const PROC_NET_ROUTE: &str = "/proc/net/route";
const PROC_NET_IPV6_ROUTE: &str = "/proc/net/ipv6_route";
const SYS_CLASS_NET: &str = "/sys/class/net";
const LINUX_ARPHRD_ETHER: u32 = 1;
const LINUX_ROUTE_FLAG_UP: u32 = 0x1;
const IPV4_DEFAULT_DESTINATION: &str = "00000000";
const IPV6_DEFAULT_DESTINATION: &str = "00000000000000000000000000000000";
const IPV6_DEFAULT_PREFIX_LEN: &str = "00";

struct FallbackPaths<'a> {
   ipv4_routes: &'a Path,
   ipv6_routes: &'a Path,
   sys_class_net: &'a Path,
}

impl Default for FallbackPaths<'static> {
   fn default() -> Self {
      Self {
         ipv4_routes: Path::new(PROC_NET_ROUTE),
         ipv6_routes: Path::new(PROC_NET_IPV6_ROUTE),
         sys_class_net: Path::new(SYS_CLASS_NET),
      }
   }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConnectedState {
   Connected,
   Constrained,
   Disconnected,
   Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ConnectionDetails {
   metered: Option<bool>,
   roaming: Option<bool>,
   connection_type: ConnectionType,
}

impl Default for ConnectionDetails {
   fn default() -> Self {
      Self {
         metered: None,
         roaming: None,
         connection_type: ConnectionType::Unknown,
      }
   }
}

/// Returns the current Linux network connection status.
///
/// NetworkManager is preferred when available because it exposes cached
/// connectivity, primary-route, transport, and metered state over D-Bus. Systems
/// without NetworkManager fall back to passive kernel state only.
pub(crate) fn connection_status() -> Result<ConnectionStatus> {
   // Drive connection creation and every D-Bus operation on the same runtime.
   zbus::block_on(async {
      connection_status_from_connection(system_bus_connection().await, &FallbackPaths::default())
         .await
   })
}

async fn connection_status_from_connection(
   connection: zbus::Result<Connection>,
   fallback_paths: &FallbackPaths<'_>,
) -> Result<ConnectionStatus> {
   debug!("querying Linux connection status");

   let connection = match connection {
      Ok(connection) => {
         debug!("connected to Linux system D-Bus");
         connection
      }
      Err(error) => {
         // Debug rather than warn: without a system bus, the change watcher's
         // periodic check makes this read every few seconds.
         debug!(%error, "failed to connect to Linux system bus; using passive fallback");
         return Ok(fallback_connection_status(fallback_paths));
      }
   };

   match service_has_owner(&connection, NETWORK_MANAGER_SERVICE).await {
      Ok(true) => {
         debug!("NetworkManager service is present");

         match network_manager_connection_status(&connection).await {
            Ok(status) => {
               debug!(
                  ?status,
                  "resolved Linux connection status via NetworkManager"
               );
               Ok(status)
            }
            Err(error) => {
               // Debug, as above: while NetworkManager does not answer, the
               // periodic check repeats this read every few seconds.
               debug!(%error, "failed to query NetworkManager; using passive fallback");
               Ok(fallback_connection_status(fallback_paths))
            }
         }
      }
      Ok(false) => {
         debug!("NetworkManager service is not present; using passive fallback");
         Ok(fallback_connection_status(fallback_paths))
      }
      Err(error) => {
         // Debug, as above: the periodic check repeats this read every few
         // seconds.
         debug!(%error, "failed to probe NetworkManager service; using passive fallback");
         Ok(fallback_connection_status(fallback_paths))
      }
   }
}

/// Returns the supported physical connection transport classes.
pub(crate) fn supported_connection_types() -> Result<Vec<ConnectionType>> {
   zbus::block_on(async {
      supported_connection_types_from_connection(
         system_bus_connection().await,
         &FallbackPaths::default(),
      )
      .await
   })
}

async fn supported_connection_types_from_connection(
   connection: zbus::Result<Connection>,
   fallback_paths: &FallbackPaths<'_>,
) -> Result<Vec<ConnectionType>> {
   debug!("querying Linux supported connection types");

   // Prefer NetworkManager's realized `Devices` list. Its D-Bus docs describe
   // `Devices` as the network devices currently known to NetworkManager, while
   // `AllDevices` can include placeholders that do not correspond to real,
   // present hardware:
   // https://networkmanager.dev/docs/api/latest/gdbus-org.freedesktop.NetworkManager.html
   let connection = match connection {
      Ok(connection) => connection,
      Err(error) => {
         warn!(%error, "failed to connect to Linux system bus; using sysfs fallback");
         return supported_types_from_sysfs(fallback_paths.sys_class_net);
      }
   };

   match service_has_owner(&connection, NETWORK_MANAGER_SERVICE).await {
      Ok(true) => match network_manager_supported_connection_types(&connection).await {
         Ok(connection_types) => Ok(connection_types),
         Err(error) => {
            warn!(%error, "failed to query NetworkManager devices; using sysfs fallback");
            supported_types_from_sysfs(fallback_paths.sys_class_net)
         }
      },
      Ok(false) => supported_types_from_sysfs(fallback_paths.sys_class_net),
      Err(error) => {
         warn!(%error, "failed to probe NetworkManager service; using sysfs fallback");
         supported_types_from_sysfs(fallback_paths.sys_class_net)
      }
   }
}

async fn network_manager_supported_connection_types(
   connection: &Connection,
) -> zbus::Result<Vec<ConnectionType>> {
   let manager = dbus_proxy(
      connection,
      NETWORK_MANAGER_SERVICE,
      NETWORK_MANAGER_PATH,
      NETWORK_MANAGER_INTERFACE,
   )
   .await?;
   let devices = manager
      .get_property::<Vec<OwnedObjectPath>>("Devices")
      .await?;

   collect_supported_connection_types_from_devices(devices, async |device| {
      // DeviceType is the NetworkManager transport enum. Values used below are
      // from the NetworkManager D-Bus type reference:
      // https://networkmanager.pages.freedesktop.org/NetworkManager/NetworkManager/nm-dbus-types.html
      let device_proxy = dbus_proxy(
         connection,
         NETWORK_MANAGER_SERVICE,
         device.as_str(),
         NETWORK_MANAGER_DEVICE_INTERFACE,
      )
      .await?;
      device_proxy.get_property::<u32>("DeviceType").await
   })
   .await
}

async fn system_bus_connection() -> zbus::Result<Connection> {
   bus_connection(ConnectionBuilder::system()).await
}

async fn bus_connection(builder: ConnectionBuilder<'_>) -> zbus::Result<Connection> {
   builder.method_timeout(DBUS_METHOD_TIMEOUT).build().await
}

async fn network_manager_connection_status(
   connection: &Connection,
) -> zbus::Result<ConnectionStatus> {
   let manager = dbus_proxy(
      connection,
      NETWORK_MANAGER_SERVICE,
      NETWORK_MANAGER_PATH,
      NETWORK_MANAGER_INTERFACE,
   )
   .await?;

   // `Connectivity` is a cached property. `FULL` and `PORTAL` are connected,
   // `LIMITED` is connected and constrained, and `UNKNOWN` uses NM's `State`.
   let connectivity = manager.get_property::<u32>("Connectivity").await?;
   debug!(connectivity, "queried NetworkManager connectivity state");

   let connectivity_state = match map_connectivity(connectivity) {
      ConnectedState::Unknown => {
         let state = manager.get_property::<u32>("State").await?;
         debug!(
            connectivity,
            state, "NetworkManager connectivity is unknown; falling back to state"
         );
         connectivity_state_from_global_state(state)
      }
      connectivity_state => connectivity_state,
   };
   let connected = matches!(
      connectivity_state,
      ConnectedState::Connected | ConnectedState::Constrained
   );

   if !connected {
      debug!(
         connectivity,
         "NetworkManager connectivity does not indicate active internet access"
      );
      return Ok(ConnectionStatus::disconnected());
   }

   let details = match primary_connection_details(connection, &manager).await {
      Ok(details) => details,
      Err(error) => {
         warn!(%error, "failed to resolve Linux primary connection details; policy state is unknown");
         ConnectionDetails::default()
      }
   };

   // NM's `ConnectivityCheckEnabled` is true only when a check URI and interval
   // are configured and the check is switched on. A failed read leaves the
   // portal state unknown rather than failing the status call.
   let connectivity_check_enabled = manager
      .get_property::<bool>("ConnectivityCheckEnabled")
      .await
      .unwrap_or_else(|error| {
         debug!(%error, "failed to read NetworkManager connectivity check state");
         false
      });

   Ok(ConnectionStatus {
      connected: true,
      metered: details.metered,
      constrained: constrained_status(connectivity_state, details.metered, details.roaming),
      captive_portal: captive_portal_status(connectivity, connectivity_check_enabled),
      connection_type: details.connection_type,
   })
}

async fn primary_connection_details(
   connection: &Connection,
   manager: &Proxy<'_>,
) -> zbus::Result<ConnectionDetails> {
   // NetworkManager chooses the primary connection for the default route. Its
   // active connection object is the stable way to find the devices that should
   // drive transport and metered decisions.
   let primary_connection = manager
      .get_property::<OwnedObjectPath>("PrimaryConnection")
      .await?;
   debug!(
      primary_connection = %primary_connection.as_str(),
      "queried NetworkManager primary connection"
   );

   if is_root_path(&primary_connection) {
      warn!("NetworkManager returned no primary connection; policy state is unknown");
      return Ok(ConnectionDetails::default());
   }

   let active_connection = dbus_proxy(
      connection,
      NETWORK_MANAGER_SERVICE,
      primary_connection.as_str(),
      NETWORK_MANAGER_ACTIVE_CONNECTION_INTERFACE,
   )
   .await?;
   let devices = active_connection
      .get_property::<Vec<OwnedObjectPath>>("Devices")
      .await?;
   debug!(
      device_count = devices.len(),
      primary_connection = %primary_connection.as_str(),
      "queried NetworkManager primary connection devices"
   );

   if devices.is_empty() {
      warn!("NetworkManager primary connection has no devices; policy state is unknown");
      return Ok(ConnectionDetails::default());
   }

   let mut details = ConnectionDetails::default();
   let mut read_any_device = false;
   let mut metered_states = Vec::with_capacity(devices.len());
   let mut roaming_states = Vec::with_capacity(devices.len());

   for device in devices {
      match device_details(connection, &device).await {
         Ok(device_details) => {
            read_any_device = true;
            metered_states.push(device_details.metered);
            roaming_states.push(device_details.roaming);
            if details.connection_type == ConnectionType::Unknown {
               details.connection_type = device_details.connection_type;
            }

            debug!(
               device = %device.as_str(),
               metered = ?device_details.metered,
               roaming = ?device_details.roaming,
               connection_type = ?device_details.connection_type,
               "resolved NetworkManager device details"
            );
         }
         Err(error) => {
            warn!(%error, device = %device.as_str(), "failed to read NetworkManager device");
            metered_states.push(None);
            roaming_states.push(None);
         }
      }
   }

   if !read_any_device {
      warn!(
         "failed to read any NetworkManager primary connection devices; policy state is unknown"
      );
   }

   details.metered = combine_policy_states(metered_states);
   details.roaming = combine_policy_states(roaming_states);

   Ok(details)
}

async fn device_details(
   connection: &Connection,
   device: &OwnedObjectPath,
) -> zbus::Result<ConnectionDetails> {
   let device_proxy = dbus_proxy(
      connection,
      NETWORK_MANAGER_SERVICE,
      device.as_str(),
      NETWORK_MANAGER_DEVICE_INTERFACE,
   )
   .await?;

   // DeviceType gives the transport class; Metered lives on the device, not on
   // the active connection.
   let device_type = device_proxy.get_property::<u32>("DeviceType").await?;
   let connection_type = map_device_type(device_type);
   debug!(
      device = %device.as_str(),
      device_type,
      connection_type = ?connection_type,
      "queried NetworkManager device type"
   );

   let metered = match device_proxy.get_property::<u32>("Metered").await {
      Ok(metered) => {
         let metered_status = metered_status(metered);
         debug!(
            device = %device.as_str(),
            metered,
            metered_status = ?metered_status,
            "queried NetworkManager device metered state"
         );
         metered_status
      }
      Err(error) => {
         warn!(%error, device = %device.as_str(), "failed to read NetworkManager device metered state; metering is unknown");
         None
      }
   };
   let roaming = connection_type_roaming_status(connection_type, async || {
      modem_is_roaming(connection, &device_proxy).await
   })
   .await;

   Ok(ConnectionDetails {
      metered,
      roaming,
      connection_type,
   })
}

async fn connection_type_roaming_status(
   connection_type: ConnectionType,
   cellular_status: impl AsyncFnOnce() -> Option<bool>,
) -> Option<bool> {
   if connection_type == ConnectionType::Cellular {
      cellular_status().await
   } else {
      // NetworkManager's modem type maps to Cellular. Every other mapped or
      // unknown transport is therefore definitively outside roaming policy.
      Some(false)
   }
}

async fn modem_is_roaming(connection: &Connection, device_proxy: &Proxy<'_>) -> Option<bool> {
   // NM modem devices expose a `Udi` that usually points at the corresponding
   // ModemManager object. Only that object can tell us whether the cellular
   // registration state is roaming.
   match service_has_owner(connection, MODEM_MANAGER_SERVICE).await {
      Ok(true) => {}
      Ok(false) => {
         debug!("ModemManager service is not present; roaming is unknown");
         return None;
      }
      Err(error) => {
         warn!(%error, "failed to probe ModemManager service; roaming is unknown");
         return None;
      }
   }

   let udi = match device_proxy.get_property::<String>("Udi").await {
      Ok(udi) => {
         debug!(udi, "queried NetworkManager modem Udi");
         udi
      }
      Err(error) => {
         warn!(%error, "failed to read NetworkManager modem Udi; roaming is unknown");
         return None;
      }
   };

   if !is_modem_manager_modem_path(&udi) {
      debug!(
         udi,
         "NetworkManager modem Udi is not a ModemManager modem path"
      );
      return None;
   }

   let modem_path = match ObjectPath::try_from(udi.as_str()) {
      Ok(path) => path,
      Err(error) => {
         warn!(%error, udi, "NetworkManager modem Udi is not a valid D-Bus object path");
         return None;
      }
   };

   let modem = match dbus_proxy(
      connection,
      MODEM_MANAGER_SERVICE,
      modem_path.as_str(),
      MODEM_MANAGER_3GPP_INTERFACE,
   )
   .await
   {
      Ok(modem) => modem,
      Err(error) => {
         warn!(%error, "failed to create ModemManager proxy; roaming is unknown");
         return None;
      }
   };

   match modem.get_property::<u32>("RegistrationState").await {
      Ok(registration_state) => {
         let roaming = roaming_status(registration_state);
         debug!(
            registration_state,
            roaming = ?roaming,
            "queried ModemManager 3GPP registration state"
         );
         roaming
      }
      Err(error) => {
         warn!(%error, "failed to read ModemManager 3GPP registration state; roaming is unknown");
         None
      }
   }
}

async fn dbus_proxy<'a>(
   connection: &'a Connection,
   destination: &'a str,
   path: &'a str,
   interface: &'a str,
) -> zbus::Result<Proxy<'a>> {
   ProxyBuilder::new(connection)
      .destination(destination)
      .path(path)
      .interface(interface)
      .cache_properties(CacheProperties::No)
      .build()
      .await
}

async fn service_has_owner(connection: &Connection, service: &str) -> zbus::Result<bool> {
   let proxy = DBusProxy::builder(connection)
      .destination(DBUS_SERVICE)
      .cache_properties(CacheProperties::No)
      .build()
      .await?;
   let service_name = BusName::try_from(service)?;

   Ok(proxy.name_has_owner(service_name).await?)
}

fn fallback_connection_status(paths: &FallbackPaths<'_>) -> ConnectionStatus {
   // Systems that do not run NetworkManager still commonly expose kernel route
   // tables through /proc. An up, non-loopback default route is the strongest
   // passive signal available without probing the network.
   let ipv4_route_table = match fs::read_to_string(paths.ipv4_routes) {
      Ok(route_table) => route_table,
      Err(error) => {
         // The periodic check reads it every few seconds.
         debug!(%error, "failed to read Linux IPv4 route table");
         String::new()
      }
   };
   let ipv6_route_table = match fs::read_to_string(paths.ipv6_routes) {
      Ok(route_table) => route_table,
      Err(error) => {
         // Hosts without IPv6 have no table, and the periodic check reads it
         // every few seconds.
         debug!(%error, "failed to read Linux IPv6 route table");
         String::new()
      }
   };

   fallback_connection_status_from_routes(&ipv4_route_table, &ipv6_route_table, paths.sys_class_net)
}

fn fallback_connection_status_from_routes(
   ipv4_route_table: &str,
   ipv6_route_table: &str,
   sys_class_net: &Path,
) -> ConnectionStatus {
   let Some(iface) = default_ipv4_route_interface(ipv4_route_table)
      .or_else(|| default_ipv6_route_interface(ipv6_route_table))
   else {
      debug!("Linux route table does not contain an up, non-loopback default route");
      return ConnectionStatus::disconnected();
   };

   let connection_type = infer_transport_from_sysfs(sys_class_net, &iface);
   let status = ConnectionStatus {
      connected: true,
      metered: None,
      constrained: None,
      captive_portal: None,
      connection_type,
   };

   debug!(
      iface,
      connection_type = ?status.connection_type,
      "resolved Linux connection status via passive fallback without cost information"
   );

   status
}

fn map_connectivity(connectivity: u32) -> ConnectedState {
   match connectivity {
      NM_CONNECTIVITY_FULL | NM_CONNECTIVITY_PORTAL => ConnectedState::Connected,
      NM_CONNECTIVITY_LIMITED => ConnectedState::Constrained,
      NM_CONNECTIVITY_NONE => ConnectedState::Disconnected,
      _ => ConnectedState::Unknown,
   }
}

/// Uses the raw `Connectivity` value, so `UNKNOWN` stays unknown after the
/// `State` fallback.
///
/// With the check disabled, NM turns its fake result into an optimistic `FULL`
/// or `LIMITED` without testing anything, so neither rules out a portal.
fn captive_portal_status(connectivity: u32, connectivity_check_enabled: bool) -> Option<bool> {
   match connectivity {
      NM_CONNECTIVITY_PORTAL => Some(true),
      NM_CONNECTIVITY_FULL | NM_CONNECTIVITY_LIMITED if connectivity_check_enabled => Some(false),
      _ => None,
   }
}

fn has_global_connectivity(state: u32) -> bool {
   state == NM_STATE_CONNECTED_GLOBAL
}

fn connectivity_state_from_global_state(state: u32) -> ConnectedState {
   if has_global_connectivity(state) {
      ConnectedState::Connected
   } else {
      ConnectedState::Disconnected
   }
}

fn map_device_type(device_type: u32) -> ConnectionType {
   match device_type {
      NM_DEVICE_TYPE_ETHERNET => ConnectionType::Ethernet,
      NM_DEVICE_TYPE_WIFI => ConnectionType::Wifi,
      NM_DEVICE_TYPE_MODEM => ConnectionType::Cellular,
      _ => ConnectionType::Unknown,
   }
}

fn collect_supported_connection_types(
   device_types: impl IntoIterator<Item = u32>,
) -> Vec<ConnectionType> {
   let mut connection_types = ConnectionTypes::new();

   for device_type in device_types {
      connection_types.insert(map_device_type(device_type));
   }

   connection_types.into_vec()
}

async fn collect_supported_connection_types_from_devices<E>(
   devices: impl IntoIterator<Item = OwnedObjectPath>,
   mut read_device_type: impl AsyncFnMut(&OwnedObjectPath) -> std::result::Result<u32, E>,
) -> std::result::Result<Vec<ConnectionType>, E>
where
   E: std::fmt::Display,
{
   let mut device_types = Vec::new();
   let mut first_error = None;

   for device in devices {
      match read_device_type(&device).await {
         Ok(device_type) => {
            debug!(
               device = %device.as_str(),
               device_type,
               "queried NetworkManager supported device type"
            );
            device_types.push(device_type);
         }
         Err(error) => {
            warn!(%error, device = %device.as_str(), "failed to read NetworkManager device type");
            first_error.get_or_insert(error);
         }
      }
   }

   let connection_types = collect_supported_connection_types(device_types);

   if connection_types.is_empty()
      && let Some(error) = first_error
   {
      return Err(error);
   }

   Ok(connection_types)
}

fn metered_status(metered: u32) -> Option<bool> {
   if metered == NM_METERED_UNKNOWN {
      return None;
   }

   match metered {
      NM_METERED_YES | NM_METERED_GUESS_YES => Some(true),
      NM_METERED_NO | NM_METERED_GUESS_NO => Some(false),
      _ => None,
   }
}

fn constrained_status(
   connectivity_state: ConnectedState,
   metered: Option<bool>,
   roaming: Option<bool>,
) -> Option<bool> {
   // NetworkManager does not expose a separate background-data policy signal.
   // Treat limited connectivity or an explicitly or guessed metered primary
   // device as constrained so callers can avoid discretionary data use on Linux.
   let connectivity_constrained = match connectivity_state {
      ConnectedState::Constrained => Some(true),
      ConnectedState::Connected | ConnectedState::Disconnected => Some(false),
      ConnectedState::Unknown => None,
   };

   combine_policy_states([connectivity_constrained, metered, roaming])
}

/// Combines independent policy signals without losing uncertainty. A confirmed
/// restriction wins, but a safe result requires every signal to be known false.
fn combine_policy_states(states: impl IntoIterator<Item = Option<bool>>) -> Option<bool> {
   let mut saw_known_state = false;
   let mut all_states_known = true;

   for state in states {
      match state {
         Some(true) => return Some(true),
         Some(false) => saw_known_state = true,
         None => all_states_known = false,
      }
   }

   (saw_known_state && all_states_known).then_some(false)
}

fn roaming_status(registration_state: u32) -> Option<bool> {
   match registration_state {
      MM_MODEM_3GPP_REGISTRATION_STATE_UNKNOWN => None,
      MM_MODEM_3GPP_REGISTRATION_STATE_ROAMING
      | MM_MODEM_3GPP_REGISTRATION_STATE_ROAMING_SMS_ONLY
      | MM_MODEM_3GPP_REGISTRATION_STATE_ROAMING_CSFB_NOT_PREFERRED => Some(true),
      ..=MM_MODEM_3GPP_REGISTRATION_STATE_ATTACHED_RLOS => Some(false),
      _ => None,
   }
}

fn is_modem_manager_modem_path(path: &str) -> bool {
   path.starts_with(MODEM_MANAGER_MODEM_PREFIX) && ObjectPath::try_from(path).is_ok()
}

fn is_root_path(path: &OwnedObjectPath) -> bool {
   path.as_str() == "/"
}

fn default_ipv4_route_interface(route_table: &str) -> Option<String> {
   route_table.lines().skip(1).find_map(|line| {
      let fields: Vec<_> = line.split_whitespace().collect();

      if fields.len() < 4 {
         return None;
      }

      let iface = fields[0];
      let destination = fields[1];
      let flags = fields[3];

      if destination == IPV4_DEFAULT_DESTINATION && iface != "lo" && route_is_up(flags) {
         Some(iface.to_owned())
      } else {
         None
      }
   })
}

fn default_ipv6_route_interface(route_table: &str) -> Option<String> {
   route_table.lines().find_map(|line| {
      let fields: Vec<_> = line.split_whitespace().collect();

      if fields.len() < 10 {
         return None;
      }

      let destination = fields[0];
      let prefix_len = fields[1];
      let flags = fields[8];
      let iface = fields[9];

      if destination == IPV6_DEFAULT_DESTINATION
         && prefix_len == IPV6_DEFAULT_PREFIX_LEN
         && iface != "lo"
         && route_is_up(flags)
      {
         Some(iface.to_owned())
      } else {
         None
      }
   })
}

fn route_is_up(flags: &str) -> bool {
   u32::from_str_radix(flags, 16).is_ok_and(|flags| flags & LINUX_ROUTE_FLAG_UP != 0)
}

fn infer_transport_from_sysfs(sys_class_net: &Path, iface: &str) -> ConnectionType {
   match try_infer_transport_from_sysfs(sys_class_net, iface) {
      Ok(connection_type) => connection_type,
      Err(error) => {
         // The periodic check classifies it every few seconds.
         debug!(message = %error.message, iface, "failed to classify sysfs fallback interface");
         ConnectionType::Unknown
      }
   }
}

struct SysfsTransportError {
   message: String,
   code: Option<i32>,
}

fn try_infer_transport_from_sysfs(
   sys_class_net: &Path,
   iface: &str,
) -> std::result::Result<ConnectionType, SysfsTransportError> {
   let interface_path = sys_class_net.join(iface);

   if has_wifi_marker(&interface_path) {
      debug!(iface, "sysfs classified fallback interface as Wi-Fi");
      return Ok(ConnectionType::Wifi);
   }

   if has_wwan_marker(&interface_path) {
      debug!(iface, "sysfs classified fallback interface as cellular");
      return Ok(ConnectionType::Cellular);
   }

   let type_path = interface_path.join("type");
   let interface_type = fs::read_to_string(&type_path).map_err(|error| SysfsTransportError {
      message: format!(
         "failed to read Linux sysfs interface type at {}: {error}",
         type_path.display()
      ),
      code: error.raw_os_error(),
   })?;
   let interface_type =
      interface_type
         .trim()
         .parse::<u32>()
         .map_err(|error| SysfsTransportError {
            message: format!(
               "failed to parse Linux sysfs interface type at {}: {error}",
               type_path.display()
            ),
            code: None,
         })?;

   if interface_type == LINUX_ARPHRD_ETHER {
      debug!(iface, "sysfs classified fallback interface as Ethernet");
      return Ok(ConnectionType::Ethernet);
   }

   debug!(iface, "sysfs could not classify fallback interface");
   Ok(ConnectionType::Unknown)
}

fn supported_types_from_sysfs(sys_class_net: &Path) -> Result<Vec<ConnectionType>> {
   // `/sys/class/net` is the kernel's sysfs view of present network interfaces.
   // This fallback is intentionally passive, matching the status fallback above:
   // https://docs.kernel.org/networking/net-sysfs.html
   let entries = fs::read_dir(sys_class_net).map_err(|error| {
      Error::SupportedConnectionTypesDetectionFailed {
         message: format!(
            "failed to read Linux sysfs network interfaces at {}: {error}",
            sys_class_net.display()
         ),
         code: error.raw_os_error(),
      }
   })?;

   let mut connection_types = ConnectionTypes::new();
   let mut first_error = None;

   for entry in entries {
      let entry = match entry {
         Ok(entry) => entry,
         Err(error) => {
            let error = SysfsTransportError {
               message: format!(
                  "failed to enumerate Linux sysfs network interfaces at {}: {error}",
                  sys_class_net.display()
               ),
               code: error.raw_os_error(),
            };

            warn!(message = %error.message, "failed to enumerate supported sysfs interface");
            first_error.get_or_insert(error);
            continue;
         }
      };
      let iface = entry.file_name();
      let iface = iface.to_string_lossy();

      if iface == "lo" || is_virtual_sysfs_interface(&entry.path()) {
         continue;
      }

      match try_infer_transport_from_sysfs(sys_class_net, &iface) {
         Ok(connection_type) => connection_types.insert(connection_type),
         Err(error) => {
            warn!(message = %error.message, iface = %iface, "failed to classify supported sysfs interface");
            first_error.get_or_insert(error);
         }
      }
   }

   let connection_types = connection_types.into_vec();

   if connection_types.is_empty()
      && let Some(error) = first_error
   {
      return Err(Error::SupportedConnectionTypesDetectionFailed {
         message: error.message,
         code: error.code,
      });
   }

   Ok(connection_types)
}

fn is_virtual_sysfs_interface(interface_path: &Path) -> bool {
   // Virtual interfaces are exposed under sysfs `virtual/net`; physical
   // devices normally resolve through their backing device path. Excluding this
   // keeps bridges, tunnels, loopback-like devices, and veth pairs out of the
   // supported physical transport list.
   // https://docs.kernel.org/filesystems/sysfs.html
   path_has_exact_component(interface_path, "virtual")
      || path_has_exact_component(interface_path.join("device"), "virtual")
}

fn has_wifi_marker(interface_path: &Path) -> bool {
   interface_path.join("wireless").exists()
      || interface_path.join("phy80211").exists()
      || interface_path.join("ieee80211").exists()
      || interface_path.join("device").join("ieee80211").exists()
}

fn has_wwan_marker(interface_path: &Path) -> bool {
   interface_path.join("wwan").exists()
      || interface_path.join("device").join("wwan").exists()
      || path_has_exact_component(interface_path.join("device").join("subsystem"), "wwan")
}

fn path_has_exact_component(path: impl AsRef<Path>, marker: &str) -> bool {
   let Ok(path) = fs::canonicalize(path) else {
      return false;
   };

   path.components().any(|component| {
      component
         .as_os_str()
         .to_string_lossy()
         .eq_ignore_ascii_case(marker)
   })
}

/// Keeps the watcher threads running. Dropping it stops them.
///
/// The `connectivity-watch` thread runs the D-Bus subscriptions and only
/// records notifications. The `connectivity-notify` thread calls the callback,
/// so the callback can block or read the status, which starts its own D-Bus
/// runtime. Dropping waits for the watch thread, which never runs the
/// callback, but not for a callback in progress.
pub(crate) struct ConnectionWatcher {
   stop: Arc<StopSignal>,
   notifier: ChangeNotifier,
   thread: Option<JoinHandle<()>>,
}

/// Calls `on_change` when the connection may have changed, until the watcher
/// is dropped.
///
/// A `connectivity-watch` thread subscribes on the system bus to
/// NetworkManager's changes of the root properties [`connection_status`]
/// reads, and to NetworkManager starting or stopping. While NetworkManager or
/// the system bus is unavailable, [`connection_status`] uses the passive
/// fallback, which has no change signal. So the watcher calls `on_change`
/// every [`FALLBACK_CHECK_INTERVAL`] instead while the bus is unavailable,
/// NetworkManager is not running, or NetworkManager did not answer a property
/// read at the last check. It retries an unavailable bus at the same pace.
///
/// It also calls `on_change` once each subscription is in place, because
/// changes made before it were not seen, once when the bus connection ends,
/// and once [`FALLBACK_CHECK_INTERVAL`] after the subscription or the last of
/// NetworkManager's status signals and owner changes since, which catches a
/// read that fell back to the passive path while NetworkManager was busy.
/// ModemManager is not watched, so a roaming change shows up with the next
/// NetworkManager change.
pub(crate) fn watch_connection_changes(on_change: ChangeCallback) -> Result<ConnectionWatcher> {
   ConnectionWatcher::spawn(WatchConfig::system(), on_change)
}

impl ConnectionWatcher {
   fn spawn(config: WatchConfig, on_change: ChangeCallback) -> Result<Self> {
      let stop = Arc::new(StopSignal::default());
      let notifier = ChangeNotifier::spawn(on_change)?;
      let watch_notifier = notifier.clone();
      let watch_stop = Arc::clone(&stop);
      let (started_sender, started) = mpsc::sync_channel(1);
      let thread = thread::Builder::new()
         .name(String::from("connectivity-watch"))
         .spawn(move || {
            zbus::block_on(async move {
               // The runtime for the timers: the one `block_on` runs on this
               // thread, or, when zbus runs on Tokio, a shared one that a
               // helper thread runs.
               let runtime = match SharedRuntime::current() {
                  Ok(runtime) => runtime,
                  Err(error) => {
                     let _ = started_sender.send(Err(error));
                     return;
                  }
               };

               let _ = started_sender.send(Ok(()));
               until_stopped(
                  &watch_stop,
                  watch_changes(&config, &runtime, &watch_notifier),
               )
               .await;
            });
            debug!("stopped watching for Linux connection changes");
         })
         .map_err(|error| {
            notifier.stop();
            Error::DetectionFailed {
               message: format!("failed to start the connection change watcher: {error}"),
               code: error.raw_os_error(),
            }
         })?;
      let watcher = Self {
         stop,
         notifier,
         thread: Some(thread),
      };

      // Dropping `watcher` on failure reaps the thread.
      match started.recv() {
         Ok(Ok(())) => Ok(watcher),
         Ok(Err(error)) => Err(Error::DetectionFailed {
            message: format!("failed to start the connection change watcher runtime: {error}"),
            code: error.raw_os_error(),
         }),
         Err(_) => Err(Error::DetectionFailed {
            message: String::from("the connection change watcher stopped while starting"),
            code: None,
         }),
      }
   }
}

impl Drop for ConnectionWatcher {
   fn drop(&mut self) {
      self.notifier.stop();
      self.stop.stop();

      // The watch thread never runs the callback, so joining it cannot wait on
      // a lock the caller holds.
      if let Some(thread) = self.thread.take() {
         let _ = thread.join();
      }
   }
}

/// Where the watcher connects and how often it checks without a change
/// signal. Tests point it at a private bus.
struct WatchConfig {
   bus_address: Option<String>,
   check_interval: Duration,
}

impl WatchConfig {
   fn system() -> Self {
      Self {
         bus_address: None,
         check_interval: FALLBACK_CHECK_INTERVAL,
      }
   }

   async fn connect(&self) -> zbus::Result<Connection> {
      match &self.bus_address {
         Some(address) => bus_connection(ConnectionBuilder::address(address.as_str())).await,
         None => system_bus_connection().await,
      }
   }
}

/// Tells the watcher thread to stop, from any thread.
#[derive(Default)]
struct StopSignal {
   stopped: AtomicBool,
   event: Event,
}

impl StopSignal {
   fn stop(&self) {
      self.stopped.store(true, Ordering::SeqCst);
      self.event.notify(usize::MAX);
   }

   fn is_stopped(&self) -> bool {
      self.stopped.load(Ordering::SeqCst)
   }

   async fn wait(&self) {
      loop {
         if self.is_stopped() {
            return;
         }

         // Listen before the last check, so a stop in between still wakes it.
         let listener = self.event.listen();

         if self.is_stopped() {
            return;
         }
         listener.await;
      }
   }
}

/// Records notifications for the `connectivity-notify` thread, which calls the
/// watcher's callback after each. Notifications made before a call starts are
/// merged into that call, which still comes after the last of them.
#[derive(Clone)]
struct ChangeNotifier {
   shared: Arc<NotifierShared>,
}

#[derive(Default)]
struct NotifierShared {
   state: Mutex<NotifierState>,
   wake: Condvar,
}

#[derive(Default)]
struct NotifierState {
   pending: bool,
   stopped: bool,
}

impl ChangeNotifier {
   fn spawn(on_change: ChangeCallback) -> Result<Self> {
      let notifier = Self {
         shared: Arc::default(),
      };
      let shared = Arc::clone(&notifier.shared);

      thread::Builder::new()
         .name(String::from("connectivity-notify"))
         .spawn(move || call_after_notifications(&shared, &on_change))
         .map_err(|error| Error::DetectionFailed {
            message: format!("failed to start the connection change notifier: {error}"),
            code: error.raw_os_error(),
         })?;

      Ok(notifier)
   }

   fn notify(&self) {
      let mut state = self.shared.lock();

      if !state.stopped {
         state.pending = true;
         self.shared.wake.notify_one();
      }
   }

   fn stop(&self) {
      self.shared.lock().stopped = true;
      self.shared.wake.notify_one();
   }
}

impl NotifierShared {
   fn lock(&self) -> MutexGuard<'_, NotifierState> {
      self.state.lock().unwrap_or_else(PoisonError::into_inner)
   }
}

/// The `connectivity-notify` thread. It checks for a stop before each call, so
/// only a call already in progress can still run once the watcher is dropped.
fn call_after_notifications(shared: &NotifierShared, on_change: &ChangeCallback) {
   let mut state = shared.lock();

   loop {
      if state.stopped {
         return;
      }

      if !state.pending {
         state = shared
            .wake
            .wait(state)
            .unwrap_or_else(PoisonError::into_inner);
         continue;
      }

      state.pending = false;
      drop(state);

      // A panic must not end the notifier thread.
      if catch_unwind(AssertUnwindSafe(|| on_change())).is_err() {
         warn!("a connection change callback panicked");
      }

      state = shared.lock();
   }
}

/// Runs `work` until `stop` is signalled, whatever `work` is waiting for.
async fn until_stopped(stop: &StopSignal, work: impl Future<Output = ()>) {
   let mut stopped = pin!(stop.wait());
   let mut work = pin!(work);

   poll_fn(|cx| {
      if stopped.as_mut().poll(cx).is_ready() {
         return Poll::Ready(());
      }
      work.as_mut().poll(cx)
   })
   .await;
}

/// Subscribes to NetworkManager's changes and reports them, reconnecting
/// whenever the bus connection ends or cannot be made. Never returns.
async fn watch_changes(config: &WatchConfig, runtime: &SharedRuntime, notifier: &ChangeNotifier) {
   let shortest_delay = MIN_RECONNECT_DELAY.min(config.check_interval);
   let mut reconnect_delay = shortest_delay;
   let mut failure_reported = false;

   loop {
      match NetworkManagerSubscription::start(config).await {
         Ok(mut subscription) => {
            debug!("watching NetworkManager for Linux connection changes");
            failure_reported = false;
            notifier.notify();

            let connected_at = Instant::now();

            subscription
               .report_changes(runtime, config.check_interval, notifier)
               .await;
            drop(subscription);
            // The status can now come from the passive fallback.
            notifier.notify();

            // Only a connection that keeps ending soon after it is made
            // backs off further.
            if connected_at.elapsed() >= config.check_interval {
               reconnect_delay = shortest_delay;
            }
            debug!(
               ?reconnect_delay,
               "D-Bus connection for Linux connection changes ended; reconnecting"
            );
            runtime.sleep(reconnect_delay).await;
            reconnect_delay = reconnect_delay.saturating_mul(2).min(config.check_interval);
         }
         Err(error) => {
            if failure_reported {
               debug!(%error, "still cannot watch NetworkManager over D-Bus");
            } else {
               warn!(%error, "cannot watch NetworkManager over D-Bus; checking for connection changes periodically");
               failure_reported = true;
            }
            notifier.notify();
            runtime.sleep(config.check_interval).await;
         }
      }
   }
}

/// The signal subscriptions of one bus connection.
struct NetworkManagerSubscription {
   connection: Connection,
   owner_changes: MessageStream,
   property_changes: MessageStream,
}

enum WatchEvent {
   OwnerChanged,
   PropertiesChanged(Message),
   CheckDue,
   ConnectionEnded,
}

impl NetworkManagerSubscription {
   async fn start(config: &WatchConfig) -> zbus::Result<Self> {
      let connection = config.connect().await?;
      let owner_changes =
         MessageStream::for_match_rule(network_manager_owner_rule()?, &connection, None).await?;
      let property_changes =
         MessageStream::for_match_rule(network_manager_properties_rule()?, &connection, None)
            .await?;

      Ok(Self {
         connection,
         owner_changes,
         property_changes,
      })
   }

   /// Calls the notifier for each change until the bus connection ends.
   async fn report_changes(
      &mut self,
      runtime: &SharedRuntime,
      check_interval: Duration,
      notifier: &ChangeNotifier,
   ) {
      // Without a NetworkManager that answers, the passive fallback has no
      // change signal, so a check is due every interval. With it, one check
      // follows the subscription or the last status signal or owner change
      // since: the read each triggers can fall back to the passive path while
      // NetworkManager is busy, and no later signal would correct it.
      let mut check_at = Some(Instant::now() + check_interval);

      loop {
         match self.next_event(runtime, check_at).await {
            WatchEvent::OwnerChanged => {
               debug!("NetworkManager started or stopped");
               check_at = Some(Instant::now() + check_interval);
               notifier.notify();
            }
            WatchEvent::PropertiesChanged(message) => {
               if changes_status_property(message) {
                  check_at = Some(Instant::now() + check_interval);
                  notifier.notify();
               }
            }
            WatchEvent::CheckDue => {
               // Asked before the notification, so the read that follows finds a
               // NetworkManager that has just answered.
               let answers = network_manager_is_present(&self.connection)
                  .await
                  .unwrap_or(false);

               check_at = (!answers).then(|| Instant::now() + check_interval);
               notifier.notify();
            }
            WatchEvent::ConnectionEnded => return,
         }
      }
   }

   async fn next_event(
      &mut self,
      runtime: &SharedRuntime,
      check_at: Option<Instant>,
   ) -> WatchEvent {
      let mut check = pin!(async {
         match check_at {
            Some(deadline) => runtime.sleep_until(deadline).await,
            None => pending::<()>().await,
         }
      });

      poll_fn(|cx| {
         if let Poll::Ready(item) = Pin::new(&mut self.property_changes).poll_next(cx) {
            return Poll::Ready(stream_event(item, WatchEvent::PropertiesChanged));
         }
         if let Poll::Ready(item) = Pin::new(&mut self.owner_changes).poll_next(cx) {
            return Poll::Ready(stream_event(item, |_| WatchEvent::OwnerChanged));
         }
         check.as_mut().poll(cx).map(|()| WatchEvent::CheckDue)
      })
      .await
   }
}

/// Returns whether NetworkManager owns its name and answers. One that owns it
/// but does not answer, for example because it is stuck or confined away,
/// leaves the status to the passive fallback, so it counts as absent.
async fn network_manager_is_present(connection: &Connection) -> zbus::Result<bool> {
   Ok(
      service_has_owner(connection, NETWORK_MANAGER_SERVICE).await?
         && network_manager_answers(connection).await,
   )
}

/// Returns whether NetworkManager answers a read of a root property.
async fn network_manager_answers(connection: &Connection) -> bool {
   let connectivity = async {
      dbus_proxy(
         connection,
         NETWORK_MANAGER_SERVICE,
         NETWORK_MANAGER_PATH,
         NETWORK_MANAGER_INTERFACE,
      )
      .await?
      .get_property::<u32>("Connectivity")
      .await
   };

   match connectivity.await {
      Ok(_) => true,
      Err(error) => {
         debug!(%error, "NetworkManager does not answer; checking for connection changes periodically");
         false
      }
   }
}

fn stream_event(
   item: Option<zbus::Result<Message>>,
   event: impl FnOnce(Message) -> WatchEvent,
) -> WatchEvent {
   match item {
      Some(Ok(message)) => event(message),
      Some(Err(error)) => {
         // The socket reader reports its error once and then closes the
         // connection.
         debug!(%error, "D-Bus connection for Linux connection changes failed");
         WatchEvent::ConnectionEnded
      }
      None => WatchEvent::ConnectionEnded,
   }
}

fn network_manager_owner_rule() -> zbus::Result<OwnedMatchRule> {
   // zbus takes the bus name as a unique name and checks it, and the bus
   // replaces the sender of a peer's message with the peer's own unique name,
   // so no peer can send this signal.
   Ok(MatchRule::builder()
      .msg_type(MessageType::Signal)
      .sender(DBUS_SERVICE)
      .interface(DBUS_SERVICE)
      .member("NameOwnerChanged")
      .add_arg(NETWORK_MANAGER_SERVICE)
      .build()?
      .into())
}

fn network_manager_properties_rule() -> zbus::Result<OwnedMatchRule> {
   // The bus resolves the well-known sender to its current owner, so the rule
   // keeps matching after NetworkManager restarts.
   Ok(MatchRule::builder()
      .msg_type(MessageType::Signal)
      .sender(NETWORK_MANAGER_SERVICE)
      .path(NETWORK_MANAGER_PATH)
      .interface(DBUS_PROPERTIES_INTERFACE)
      .member("PropertiesChanged")
      .add_arg(NETWORK_MANAGER_INTERFACE)
      .build()?
      .into())
}

fn changes_status_property(message: Message) -> bool {
   // NetworkManager broadcasts its signals, and the bus checks a broadcast's
   // sender against the match rule. A signal sent to this connection directly
   // can come from any peer, because zbus does not check a well-known sender.
   if message.header().destination().is_some() {
      return false;
   }

   let Some(signal) = PropertiesChanged::from_message(message) else {
      return false;
   };

   match signal.args() {
      Ok(args) => is_status_property_change(
         args
            .changed_properties()
            .keys()
            .copied()
            .chain(args.invalidated_properties().iter().copied()),
      ),
      Err(error) => {
         // Re-reading is the safe choice when the change is unknown.
         debug!(%error, "failed to read a NetworkManager PropertiesChanged signal");
         true
      }
   }
}

fn is_status_property_change<'a>(properties: impl IntoIterator<Item = &'a str>) -> bool {
   properties
      .into_iter()
      .any(|property| NETWORK_MANAGER_STATUS_PROPERTIES.contains(&property))
}

#[cfg(test)]
mod tests {
   use super::*;
   use rstest::rstest;
   use std::fs::{self, File};
   use std::io::Write;
   use std::os::unix::fs as unix_fs;
   use std::path::PathBuf;
   use std::sync::atomic::{AtomicUsize, Ordering};

   // NetworkManager and ModemManager enum members, and kernel ARPHRD values,
   // that only the tests use.
   pub(super) const NM_CONNECTIVITY_UNKNOWN: u32 = 0;
   pub(super) const NM_STATE_DISCONNECTED: u32 = 20;
   const NM_STATE_CONNECTED_SITE: u32 = 60;
   pub(super) const MM_MODEM_3GPP_REGISTRATION_STATE_HOME: u32 = 1;
   const LINUX_ARPHRD_LOOPBACK: u32 = 772;

   static TEMP_COUNTER: AtomicUsize = AtomicUsize::new(0);

   #[test]
   fn public_linux_apis_work_without_an_async_runtime() {
      crate::connection_status()
         .expect("public status query should succeed through D-Bus or passive fallback");
      crate::supported_connection_types()
         .expect("public transport query should succeed through D-Bus or sysfs fallback");
   }

   #[test]
   fn public_change_watcher_starts_and_stops_without_an_async_runtime() {
      let watcher = crate::watch_connection_changes(|| {})
         .expect("the change watcher should start with or without a system bus");

      assert_drops_within_a_second(watcher);
   }

   #[test]
   fn limits_each_dbus_method_call_to_500_milliseconds() {
      assert_eq!(DBUS_METHOD_TIMEOUT, Duration::from_millis(500));
   }

   #[rstest]
   #[case::connectivity(&["Connectivity"], true)]
   #[case::connectivity_check_enabled(&["ConnectivityCheckEnabled"], true)]
   #[case::state(&["State"], true)]
   #[case::primary_connection(&["PrimaryConnection"], true)]
   #[case::metered(&["Metered"], true)]
   #[case::status_property_among_others(&["ActiveConnections", "State"], true)]
   #[case::other_properties(&["ActiveConnections", "Devices", "WirelessEnabled"], false)]
   #[case::no_properties(&[], false)]
   fn recognizes_network_manager_property_changes_that_affect_the_status(
      #[case] properties: &[&str],
      #[case] expected: bool,
   ) {
      assert_eq!(
         is_status_property_change(properties.iter().copied()),
         expected
      );
   }

   #[rstest]
   #[case::full(NM_CONNECTIVITY_FULL, ConnectedState::Connected)]
   #[case::none(NM_CONNECTIVITY_NONE, ConnectedState::Disconnected)]
   #[case::portal(NM_CONNECTIVITY_PORTAL, ConnectedState::Connected)]
   #[case::limited(NM_CONNECTIVITY_LIMITED, ConnectedState::Constrained)]
   #[case::unknown(NM_CONNECTIVITY_UNKNOWN, ConnectedState::Unknown)]
   #[case::unrecognized(99, ConnectedState::Unknown)]
   fn maps_connectivity_states(#[case] connectivity: u32, #[case] expected: ConnectedState) {
      assert_eq!(map_connectivity(connectivity), expected);
   }

   #[rstest]
   #[case::full(NM_CONNECTIVITY_FULL, true, Some(false))]
   #[case::portal(NM_CONNECTIVITY_PORTAL, true, Some(true))]
   #[case::limited(NM_CONNECTIVITY_LIMITED, true, Some(false))]
   #[case::unknown(NM_CONNECTIVITY_UNKNOWN, true, None)]
   #[case::unrecognized(99, true, None)]
   #[case::full_check_disabled(NM_CONNECTIVITY_FULL, false, None)]
   #[case::portal_check_disabled(NM_CONNECTIVITY_PORTAL, false, Some(true))]
   #[case::limited_check_disabled(NM_CONNECTIVITY_LIMITED, false, None)]
   fn maps_connectivity_to_captive_portal(
      #[case] connectivity: u32,
      #[case] check_enabled: bool,
      #[case] expected: Option<bool>,
   ) {
      assert_eq!(captive_portal_status(connectivity, check_enabled), expected);
   }

   #[rstest]
   #[case::connected_global(NM_STATE_CONNECTED_GLOBAL, ConnectedState::Connected)]
   #[case::connected_site(NM_STATE_CONNECTED_SITE, ConnectedState::Disconnected)]
   #[case::disconnected(NM_STATE_DISCONNECTED, ConnectedState::Disconnected)]
   fn resolves_unknown_connectivity_from_global_state(
      #[case] state: u32,
      #[case] expected: ConnectedState,
   ) {
      assert_eq!(connectivity_state_from_global_state(state), expected);
   }

   #[rstest]
   #[case::unknown(NM_METERED_UNKNOWN, None)]
   #[case::yes(NM_METERED_YES, Some(true))]
   #[case::no(NM_METERED_NO, Some(false))]
   #[case::guess_yes(NM_METERED_GUESS_YES, Some(true))]
   #[case::guess_no(NM_METERED_GUESS_NO, Some(false))]
   #[case::unrecognized(99, None)]
   fn maps_metered_states_without_collapsing_unknown(
      #[case] metered: u32,
      #[case] expected: Option<bool>,
   ) {
      assert_eq!(metered_status(metered), expected);
   }

   #[rstest]
   #[case::ethernet(NM_DEVICE_TYPE_ETHERNET, ConnectionType::Ethernet)]
   #[case::wifi(NM_DEVICE_TYPE_WIFI, ConnectionType::Wifi)]
   #[case::modem(NM_DEVICE_TYPE_MODEM, ConnectionType::Cellular)]
   #[case::unrecognized(999, ConnectionType::Unknown)]
   fn maps_network_manager_device_types(
      #[case] device_type: u32,
      #[case] expected: ConnectionType,
   ) {
      assert_eq!(map_device_type(device_type), expected);
   }

   #[rstest]
   #[case::wifi(ConnectionType::Wifi)]
   #[case::ethernet(ConnectionType::Ethernet)]
   #[case::unknown(ConnectionType::Unknown)]
   fn treats_non_cellular_connection_types_as_not_roaming(#[case] connection_type: ConnectionType) {
      assert_eq!(
         zbus::block_on(connection_type_roaming_status(
            connection_type,
            async || { panic!("non-cellular transport must not query ModemManager") }
         )),
         Some(false)
      );
   }

   #[test]
   fn uses_cellular_status_for_cellular_connection_type() {
      assert_eq!(
         zbus::block_on(connection_type_roaming_status(
            ConnectionType::Cellular,
            async || None
         )),
         None
      );
   }

   #[test]
   fn collects_supported_connection_types_from_network_manager_device_types() {
      assert_eq!(
         collect_supported_connection_types([
            NM_DEVICE_TYPE_MODEM,
            999,
            NM_DEVICE_TYPE_WIFI,
            NM_DEVICE_TYPE_MODEM,
            NM_DEVICE_TYPE_ETHERNET,
         ]),
         vec![
            ConnectionType::Wifi,
            ConnectionType::Ethernet,
            ConnectionType::Cellular,
         ]
      );
   }

   #[test]
   fn skips_network_manager_devices_that_cannot_be_read() {
      let devices = [
         OwnedObjectPath::try_from("/org/freedesktop/NetworkManager/Devices/1").unwrap(),
         OwnedObjectPath::try_from("/org/freedesktop/NetworkManager/Devices/2").unwrap(),
         OwnedObjectPath::try_from("/org/freedesktop/NetworkManager/Devices/3").unwrap(),
      ];

      assert_eq!(
         zbus::block_on(collect_supported_connection_types_from_devices(
            devices,
            async |device| {
               match device.as_str() {
                  "/org/freedesktop/NetworkManager/Devices/1" => Ok(NM_DEVICE_TYPE_ETHERNET),
                  "/org/freedesktop/NetworkManager/Devices/2" => Err("device disappeared"),
                  "/org/freedesktop/NetworkManager/Devices/3" => Ok(NM_DEVICE_TYPE_WIFI),
                  _ => unreachable!(),
               }
            }
         ))
         .unwrap(),
         vec![ConnectionType::Wifi, ConnectionType::Ethernet]
      );
   }

   #[test]
   fn reports_failure_when_no_network_manager_device_can_be_read() {
      let devices = [
         OwnedObjectPath::try_from("/org/freedesktop/NetworkManager/Devices/1").unwrap(),
         OwnedObjectPath::try_from("/org/freedesktop/NetworkManager/Devices/2").unwrap(),
      ];

      assert!(
         zbus::block_on(collect_supported_connection_types_from_devices(
            devices,
            async |_| { Err::<u32, _>("device disappeared") }
         ))
         .is_err()
      );
   }

   #[test]
   fn reports_failure_when_only_unknown_network_manager_devices_can_be_read() {
      let devices = [
         OwnedObjectPath::try_from("/org/freedesktop/NetworkManager/Devices/1").unwrap(),
         OwnedObjectPath::try_from("/org/freedesktop/NetworkManager/Devices/2").unwrap(),
      ];

      assert!(
         zbus::block_on(collect_supported_connection_types_from_devices(
            devices,
            async |device| {
               match device.as_str() {
                  "/org/freedesktop/NetworkManager/Devices/1" => Ok(999),
                  "/org/freedesktop/NetworkManager/Devices/2" => Err("device disappeared"),
                  _ => unreachable!(),
               }
            }
         ))
         .is_err()
      );
   }

   #[rstest]
   #[case::unmetered_not_roaming(ConnectedState::Connected, Some(false), Some(false), Some(false))]
   #[case::constrained_with_unknown_signals(ConnectedState::Constrained, None, None, Some(true))]
   #[case::metered_roaming_unknown(ConnectedState::Connected, Some(true), None, Some(true))]
   #[case::metered_unknown_roaming(ConnectedState::Connected, None, Some(true), Some(true))]
   #[case::unmetered_roaming_unknown(ConnectedState::Connected, Some(false), None, None)]
   #[case::metered_unknown_roaming_unknown(ConnectedState::Connected, None, None, None)]
   fn combines_constraint_signals_without_collapsing_unknown(
      #[case] connectivity_state: ConnectedState,
      #[case] metered: Option<bool>,
      #[case] roaming: Option<bool>,
      #[case] expected: Option<bool>,
   ) {
      assert_eq!(
         constrained_status(connectivity_state, metered, roaming),
         expected
      );
   }

   #[test]
   fn global_state_fallback_is_not_constrained_when_unmetered_and_not_roaming() {
      assert_eq!(
         constrained_status(
            connectivity_state_from_global_state(NM_STATE_CONNECTED_GLOBAL),
            Some(false),
            Some(false),
         ),
         Some(false)
      );
   }

   #[test]
   fn defaults_to_unknown_connection_details() {
      let details = ConnectionDetails::default();

      assert_eq!(details.metered, None);
      assert_eq!(details.roaming, None);
      assert_eq!(details.connection_type, ConnectionType::Unknown);
   }

   #[rstest]
   #[case::roaming(MM_MODEM_3GPP_REGISTRATION_STATE_ROAMING)]
   #[case::roaming_sms_only(MM_MODEM_3GPP_REGISTRATION_STATE_ROAMING_SMS_ONLY)]
   #[case::roaming_csfb_not_preferred(MM_MODEM_3GPP_REGISTRATION_STATE_ROAMING_CSFB_NOT_PREFERRED)]
   fn marks_roaming_registration_states_as_roaming_and_constrained(
      #[case] registration_state: u32,
   ) {
      let roaming = roaming_status(registration_state);

      assert_eq!(roaming, Some(true));
      assert_eq!(
         constrained_status(ConnectedState::Connected, Some(false), roaming),
         Some(true)
      );
   }

   #[rstest]
   #[case::home(MM_MODEM_3GPP_REGISTRATION_STATE_HOME, Some(false))]
   #[case::unknown(MM_MODEM_3GPP_REGISTRATION_STATE_UNKNOWN, None)]
   #[case::unrecognized(99, None)]
   fn maps_roaming_registration_states_without_collapsing_unknown(
      #[case] registration_state: u32,
      #[case] expected: Option<bool>,
   ) {
      assert_eq!(roaming_status(registration_state), expected);
   }

   #[rstest]
   #[case::all_false(&[Some(false), Some(false)], Some(false))]
   #[case::false_then_unknown(&[Some(false), None], None)]
   #[case::unknown_then_false(&[None, Some(false)], None)]
   #[case::all_unknown(&[None, None], None)]
   #[case::true_then_unknown(&[Some(true), None], Some(true))]
   #[case::unknown_then_true(&[None, Some(true)], Some(true))]
   #[case::empty(&[], None)]
   fn combines_multiple_policy_signals_conservatively(
      #[case] states: &[Option<bool>],
      #[case] expected: Option<bool>,
   ) {
      assert_eq!(combine_policy_states(states.iter().copied()), expected);
   }

   #[rstest]
   #[case::modem_manager_modem("/org/freedesktop/ModemManager1/Modem/0", true)]
   #[case::root("/", false)]
   #[case::network_manager_device("/org/freedesktop/NetworkManager/Devices/0", false)]
   fn validates_modem_manager_modem_paths(#[case] path: &str, #[case] expected: bool) {
      assert_eq!(is_modem_manager_modem_path(path), expected);
   }

   #[rstest]
   #[case::default_route_is_parsed(
      "eth0\t00000000\t015018AC\t0003\t0\t0\t0\t00000000\t0\t0\t0\n",
      Some("eth0")
   )]
   #[case::loopback_is_ignored("lo\t00000000\t00000000\t0003\t0\t0\t0\t00000000\t0\t0\t0\n", None)]
   #[case::down_route_is_ignored(
      "eth0\t00000000\t015018AC\t0002\t0\t0\t0\t00000000\t0\t0\t0\n",
      None
   )]
   #[case::no_default_route_returns_none(
      "eth0\t005018AC\t00000000\t0001\t0\t0\t0\t00F0FFFF\t0\t0\t0\n",
      None
   )]
   #[case::malformed_row_is_ignored(
      "malformed\neth0\t00000000\t015018AC\t0003\t0\t0\t0\t00000000\t0\t0\t0\n",
      Some("eth0")
   )]
   fn finds_default_ipv4_route_interface(#[case] rows: &str, #[case] expected: Option<&str>) {
      const HEADER: &str =
         "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n";
      let route_table = format!("{HEADER}{rows}");

      assert_eq!(
         default_ipv4_route_interface(&route_table).as_deref(),
         expected
      );
   }

   #[test]
   fn passive_fallback_reports_unknown_policy_flags() {
      let temp = TempDir::new();
      let iface = temp.path().join("eth0");
      fs::create_dir_all(&iface).unwrap();
      write_interface_type(&iface, LINUX_ARPHRD_ETHER);
      let route_table = "\
Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT
eth0\t00000000\t015018AC\t0003\t0\t0\t0\t00000000\t0\t0\t0
";

      let status = fallback_connection_status_from_routes(route_table, "", temp.path());

      assert!(status.connected);
      assert_eq!(status.metered, None);
      assert_eq!(status.constrained, None);
      assert_eq!(status.captive_portal, None);
      assert_eq!(status.connection_type, ConnectionType::Ethernet);
   }

   #[rstest]
   #[case::default_route_is_parsed(
      "00000000000000000000000000000000 00 00000000000000000000000000000000 00 \
       fe800000000000000000000000000001 00000400 00000000 00000000 00000003 eth0\n",
      Some("eth0")
   )]
   #[case::loopback_is_ignored(
      "00000000000000000000000000000000 00 00000000000000000000000000000000 00 \
       00000000000000000000000000000000 ffffffff 00000001 00000000 00200200 lo\n",
      None
   )]
   #[case::down_route_is_ignored(
      "00000000000000000000000000000000 00 00000000000000000000000000000000 00 \
       fe800000000000000000000000000001 00000400 00000000 00000000 00000002 eth0\n",
      None
   )]
   #[case::no_default_route_returns_none(
      "fe800000000000000000000000000000 40 00000000000000000000000000000000 00 \
       00000000000000000000000000000000 00000100 00000001 00000000 00000001 eth0\n",
      None
   )]
   #[case::malformed_row_is_ignored(
      "malformed\n\
       00000000000000000000000000000000 00 00000000000000000000000000000000 00 \
       fe800000000000000000000000000001 00000400 00000000 00000000 00000003 eth0\n",
      Some("eth0")
   )]
   fn finds_default_ipv6_route_interface(
      #[case] route_table: &str,
      #[case] expected: Option<&str>,
   ) {
      assert_eq!(
         default_ipv6_route_interface(route_table).as_deref(),
         expected
      );
   }

   #[rstest]
   #[case::wireless_directory_is_wifi("wireless", ConnectionType::Wifi)]
   #[case::ieee80211_marker_is_wifi("ieee80211", ConnectionType::Wifi)]
   #[case::phy80211_marker_is_wifi("phy80211", ConnectionType::Wifi)]
   #[case::wwan_marker_is_cellular("device/wwan", ConnectionType::Cellular)]
   fn infers_transport_from_sysfs_marker_directory(
      #[case] marker: &str,
      #[case] expected: ConnectionType,
   ) {
      let temp = TempDir::new();
      let iface = temp.path().join("net0");
      fs::create_dir_all(iface.join(marker)).unwrap();

      assert_eq!(infer_transport_from_sysfs(temp.path(), "net0"), expected);
   }

   #[test]
   fn does_not_infer_wifi_from_80211_path_fragment() {
      let temp = TempDir::new();
      let sys_class_net = temp.path().join("not80211-device");
      let iface = sys_class_net.join("net0");
      fs::create_dir_all(&iface).unwrap();
      write_interface_type(&iface, LINUX_ARPHRD_ETHER);

      assert_eq!(
         infer_transport_from_sysfs(&sys_class_net, "net0"),
         ConnectionType::Ethernet
      );
   }

   #[test]
   fn does_not_infer_cellular_from_wwan_path_fragment() {
      let temp = TempDir::new();
      let iface = temp.path().join("net0");
      let subsystem_target = temp.path().join("notwwan-bus");
      fs::create_dir_all(iface.join("device")).unwrap();
      fs::create_dir_all(&subsystem_target).unwrap();
      unix_fs::symlink(&subsystem_target, iface.join("device").join("subsystem")).unwrap();
      write_interface_type(&iface, LINUX_ARPHRD_ETHER);

      assert_eq!(
         infer_transport_from_sysfs(temp.path(), "net0"),
         ConnectionType::Ethernet
      );
   }

   #[rstest]
   #[case::arphrd_ether_type_is_ethernet(LINUX_ARPHRD_ETHER, ConnectionType::Ethernet)]
   #[case::no_transport_signal_is_unknown(LINUX_ARPHRD_LOOPBACK, ConnectionType::Unknown)]
   fn infers_transport_from_sysfs_interface_type(
      #[case] interface_type: u32,
      #[case] expected: ConnectionType,
   ) {
      let temp = TempDir::new();
      let iface = temp.path().join("net0");
      fs::create_dir_all(&iface).unwrap();
      write_interface_type(&iface, interface_type);

      assert_eq!(infer_transport_from_sysfs(temp.path(), "net0"), expected);
   }

   #[test]
   fn supported_types_from_sysfs_ignores_virtual_interfaces() {
      let temp = TempDir::new();
      let physical = temp.path().join("enp0s1");
      let virtual_iface = temp.path().join("virtual").join("net").join("veth0");
      fs::create_dir_all(physical.join("wireless")).unwrap();
      fs::create_dir_all(&virtual_iface).unwrap();
      write_interface_type(&virtual_iface, LINUX_ARPHRD_ETHER);
      unix_fs::symlink(&virtual_iface, temp.path().join("veth0")).unwrap();

      assert_eq!(
         supported_types_from_sysfs(temp.path()).unwrap(),
         vec![ConnectionType::Wifi]
      );
   }

   #[test]
   fn supported_types_from_sysfs_returns_empty_without_transport_signal() {
      let temp = TempDir::new();
      let iface = temp.path().join("net0");
      fs::create_dir_all(&iface).unwrap();
      write_interface_type(&iface, LINUX_ARPHRD_LOOPBACK);

      assert_eq!(
         supported_types_from_sysfs(temp.path()).unwrap(),
         Vec::<ConnectionType>::new()
      );
   }

   #[test]
   fn supported_types_from_sysfs_reports_interface_type_failure() {
      let temp = TempDir::new();
      let iface = temp.path().join("net0");
      fs::create_dir_all(&iface).unwrap();
      write_file(iface.join("type"), "not-an-interface-type\n");

      assert!(matches!(
         supported_types_from_sysfs(temp.path()),
         Err(Error::SupportedConnectionTypesDetectionFailed { .. })
      ));
   }

   #[test]
   fn supported_types_from_sysfs_reports_missing_interface_type() {
      let temp = TempDir::new();
      fs::create_dir_all(temp.path().join("net0")).unwrap();

      assert!(matches!(
         supported_types_from_sysfs(temp.path()),
         Err(Error::SupportedConnectionTypesDetectionFailed { .. })
      ));
   }

   #[test]
   fn supported_types_from_sysfs_returns_partial_results_despite_failure() {
      let temp = TempDir::new();
      let wifi = temp.path().join("wlp0s20f3");
      let unreadable = temp.path().join("net0");
      fs::create_dir_all(wifi.join("wireless")).unwrap();
      fs::create_dir_all(unreadable).unwrap();

      assert_eq!(
         supported_types_from_sysfs(temp.path()).unwrap(),
         vec![ConnectionType::Wifi]
      );
   }

   #[test]
   fn supported_types_from_sysfs_reports_enumeration_failure() {
      let temp = TempDir::new();
      let missing_path = temp.path().join("missing");

      assert!(supported_types_from_sysfs(&missing_path).is_err());
   }

   fn write_file(path: impl AsRef<Path>, contents: &str) {
      let mut file = File::create(path).unwrap();
      file.write_all(contents.as_bytes()).unwrap();
   }

   fn write_interface_type(iface: &Path, interface_type: u32) {
      write_file(iface.join("type"), &format!("{interface_type}\n"));
   }

   /// Drops `value` on another thread and fails unless the drop ends within a
   /// second, so a drop that hangs fails the test instead of stalling the suite.
   pub(super) fn assert_drops_within_a_second(value: impl Send + 'static) {
      let (dropped, done) = mpsc::channel();

      thread::spawn(move || {
         drop(value);
         let _ = dropped.send(());
      });
      done
         .recv_timeout(Duration::from_secs(1))
         .expect("the drop did not end within a second");
   }

   pub(super) struct TempDir {
      path: PathBuf,
   }

   impl TempDir {
      pub(super) fn new() -> Self {
         let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
         let path = std::env::temp_dir().join(format!(
            "tauri-plugin-connectivity-linux-test-{}-{id}",
            std::process::id()
         ));

         if path.exists() {
            fs::remove_dir_all(&path).unwrap();
         }
         fs::create_dir_all(&path).unwrap();

         Self { path }
      }

      pub(super) fn path(&self) -> &Path {
         &self.path
      }
   }

   impl Drop for TempDir {
      fn drop(&mut self) {
         let _ = fs::remove_dir_all(&self.path);
      }
   }
}

#[cfg(test)]
mod dbus_tests {
   use super::tests::{
      MM_MODEM_3GPP_REGISTRATION_STATE_HOME, NM_CONNECTIVITY_UNKNOWN, NM_STATE_DISCONNECTED,
      TempDir, assert_drops_within_a_second,
   };
   use super::*;
   use rstest::rstest;
   use std::borrow::Cow;
   use std::collections::HashMap;
   use std::io::{BufRead, BufReader};
   use std::os::unix::fs::FileTypeExt;
   use std::path::PathBuf;
   use std::process::{Child, Command, Stdio};
   use std::sync::atomic::{AtomicU32, AtomicUsize};
   use std::sync::{Arc, Mutex};
   use std::time::Instant;
   use zbus::Variant;
   use zbus::names::InterfaceName;
   use zbus::object_server::SignalEmitter;

   const ACTIVE_PATH: &str = "/org/freedesktop/NetworkManager/ActiveConnection/1";
   const DEVICE_PATH: &str = "/org/freedesktop/NetworkManager/Devices/1";
   const BAD_DEVICE_PATH: &str = "/org/freedesktop/NetworkManager/Devices/2";
   const MODEM_PATH: &str = "/org/freedesktop/ModemManager1/Modem/0";

   struct PrivateBus {
      // Declared first so the daemon is gone before its directory.
      _daemon: Daemon,
      address: String,
      directory: TempDir,
   }

   impl PrivateBus {
      const SOCKET: &str = "bus";

      fn new() -> Self {
         let directory = TempDir::new();
         let address = unix_socket_address(&directory.path().join(Self::SOCKET));

         Self {
            _daemon: Daemon::start(&address),
            address,
            directory,
         }
      }

      /// Replaces the daemon with a new one at the same address, which ends
      /// every connection to the old one.
      fn restart(&mut self) {
         let staged = self.directory.path().join("next-bus");
         let daemon = Daemon::start(&unix_socket_address(&staged));

         // Move the new socket into place before the old daemon goes, so a
         // client that reconnects at once finds the new daemon.
         fs::rename(&staged, self.directory.path().join(Self::SOCKET)).unwrap();
         self._daemon = daemon;
      }

      async fn connection(&self) -> Connection {
         // Use the production timeout configuration on this private bus too.
         let connection = bus_connection(ConnectionBuilder::address(self.address.as_str()))
            .await
            .unwrap();
         assert_eq!(
            connection.method_timeout(),
            Some(Duration::from_millis(500))
         );
         connection
      }
   }

   struct Daemon(Child);

   impl Daemon {
      fn start(address: &str) -> Self {
         let child = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .arg(format!("--address={address}"))
            .stdout(Stdio::piped())
            .spawn()
            .expect("Linux D-Bus tests require dbus-daemon");
         // Establish ownership before any fallible setup so a failed test also
         // kills and reaps its daemon.
         let mut daemon = Self(child);
         let mut printed_address = String::new();
         // The daemon prints its address once it accepts connections.
         BufReader::new(daemon.0.stdout.take().unwrap())
            .read_line(&mut printed_address)
            .unwrap();
         assert!(
            !printed_address.trim().is_empty(),
            "private D-Bus failed to start"
         );
         daemon
      }
   }

   impl Drop for Daemon {
      fn drop(&mut self) {
         let _ = self.0.kill();
         let _ = self.0.wait();
      }
   }

   fn unix_socket_address(path: &Path) -> String {
      format!("unix:path={}", path.display())
   }

   struct ServiceState {
      connectivity: AtomicU32,
      global_state: AtomicU32,
      device_type: AtomicU32,
      metered: AtomicU32,
      registration: AtomicU32,
      stall: AtomicBool,
      unreadable_metered: AtomicBool,
      connectivity_check_enabled: AtomicBool,
      unreadable_connectivity_check: AtomicBool,
   }

   impl Default for ServiceState {
      fn default() -> Self {
         Self {
            connectivity: AtomicU32::new(NM_CONNECTIVITY_FULL),
            global_state: AtomicU32::new(NM_STATE_CONNECTED_GLOBAL),
            device_type: AtomicU32::new(NM_DEVICE_TYPE_WIFI),
            metered: AtomicU32::new(NM_METERED_NO),
            registration: AtomicU32::new(MM_MODEM_3GPP_REGISTRATION_STATE_HOME),
            stall: AtomicBool::new(false),
            unreadable_metered: AtomicBool::new(false),
            connectivity_check_enabled: AtomicBool::new(true),
            unreadable_connectivity_check: AtomicBool::new(false),
         }
      }
   }

   struct Manager(Arc<ServiceState>);

   impl Manager {
      async fn delay_if_stalled(&self) {
         if self.0.stall.load(Ordering::SeqCst) {
            // Eventually reply so a missing method timeout fails the assertion
            // instead of leaving the test suite waiting forever.
            zruntime::SharedRuntime::current()
               .unwrap()
               .sleep(Duration::from_secs(2))
               .await;
         }
      }
   }

   #[zbus::interface(name = "org.freedesktop.NetworkManager")]
   impl Manager {
      #[zbus(property)]
      async fn connectivity(&self) -> u32 {
         self.delay_if_stalled().await;
         self.0.connectivity.load(Ordering::SeqCst)
      }

      #[zbus(property)]
      fn connectivity_check_enabled(&self) -> zbus::fdo::Result<bool> {
         if self.0.unreadable_connectivity_check.load(Ordering::SeqCst) {
            Err(zbus::fdo::Error::Failed(
               "connectivity check state unavailable".to_owned(),
            ))
         } else {
            Ok(self.0.connectivity_check_enabled.load(Ordering::SeqCst))
         }
      }

      #[zbus(property)]
      fn state(&self) -> u32 {
         self.0.global_state.load(Ordering::SeqCst)
      }

      #[zbus(property)]
      fn primary_connection(&self) -> OwnedObjectPath {
         object_path(ACTIVE_PATH)
      }

      #[zbus(property)]
      async fn devices(&self) -> Vec<OwnedObjectPath> {
         self.delay_if_stalled().await;
         vec![object_path(DEVICE_PATH), object_path(BAD_DEVICE_PATH)]
      }
   }

   struct WrongManager;

   #[zbus::interface(name = "org.freedesktop.NetworkManager")]
   impl WrongManager {
      #[zbus(property)]
      fn connectivity(&self) -> String {
         "invalid property signature".to_owned()
      }

      #[zbus(property)]
      fn devices(&self) -> String {
         "invalid property signature".to_owned()
      }
   }

   struct ActiveConnection;

   #[zbus::interface(name = "org.freedesktop.NetworkManager.Connection.Active")]
   impl ActiveConnection {
      #[zbus(property)]
      fn devices(&self) -> Vec<OwnedObjectPath> {
         vec![object_path(DEVICE_PATH)]
      }
   }

   struct Device(Arc<ServiceState>);

   #[zbus::interface(name = "org.freedesktop.NetworkManager.Device")]
   impl Device {
      #[zbus(property)]
      fn device_type(&self) -> u32 {
         self.0.device_type.load(Ordering::SeqCst)
      }

      #[zbus(property)]
      fn metered(&self) -> zbus::fdo::Result<u32> {
         if self.0.unreadable_metered.load(Ordering::SeqCst) {
            Err(zbus::fdo::Error::Failed("metering unavailable".to_owned()))
         } else {
            Ok(self.0.metered.load(Ordering::SeqCst))
         }
      }

      #[zbus(property)]
      fn udi(&self) -> String {
         MODEM_PATH.to_owned()
      }
   }

   struct WrongDevice;

   #[zbus::interface(name = "org.freedesktop.NetworkManager.Device")]
   impl WrongDevice {
      #[zbus(property)]
      fn device_type(&self) -> String {
         "invalid property signature".to_owned()
      }
   }

   struct Modem(Arc<ServiceState>);

   #[zbus::interface(name = "org.freedesktop.ModemManager1.Modem.Modem3gpp")]
   impl Modem {
      #[zbus(property)]
      fn registration_state(&self) -> u32 {
         self.0.registration.load(Ordering::SeqCst)
      }
   }

   const IPV4_ROUTE: &str = "Iface Destination Gateway Flags\neth0 00000000 0100000A 0003\n";
   const IPV6_ROUTE: &str = "00000000000000000000000000000000 00 00000000000000000000000000000000 00 \
       fe800000000000000000000000000001 00000400 00000000 00000000 00000003 eth0\n";

   struct FallbackFixture {
      _directory: TempDir,
      ipv4_routes: PathBuf,
      ipv6_routes: PathBuf,
      sys_class_net: PathBuf,
   }

   impl FallbackFixture {
      fn new() -> Self {
         let directory = TempDir::new();
         let ipv4_routes = directory.path().join("route");
         let ipv6_routes = directory.path().join("ipv6_route");
         let sys_class_net = directory.path().join("net");
         fs::create_dir_all(sys_class_net.join("eth0")).unwrap();
         fs::write(sys_class_net.join("eth0/type"), "1\n").unwrap();
         fs::write(&ipv4_routes, IPV4_ROUTE).unwrap();
         fs::write(&ipv6_routes, "").unwrap();
         Self {
            _directory: directory,
            ipv4_routes,
            ipv6_routes,
            sys_class_net,
         }
      }

      fn paths(&self) -> FallbackPaths<'_> {
         FallbackPaths {
            ipv4_routes: &self.ipv4_routes,
            ipv6_routes: &self.ipv6_routes,
            sys_class_net: &self.sys_class_net,
         }
      }
   }

   fn assert_passive_fallback(status: &ConnectionStatus, connected: bool) {
      let expected = if connected {
         ConnectionStatus {
            connected: true,
            metered: None,
            constrained: None,
            captive_portal: None,
            connection_type: ConnectionType::Ethernet,
         }
      } else {
         ConnectionStatus::disconnected()
      };
      assert_eq!(*status, expected);
   }

   fn object_path(path: &str) -> OwnedObjectPath {
      OwnedObjectPath::try_from(path).unwrap()
   }

   async fn network_manager(bus: &PrivateBus, state: &Arc<ServiceState>) -> Connection {
      ConnectionBuilder::address(bus.address.as_str())
         .name(NETWORK_MANAGER_SERVICE)
         .serve_at(NETWORK_MANAGER_PATH, Manager(Arc::clone(state)))
         .serve_at(ACTIVE_PATH, ActiveConnection)
         .serve_at(DEVICE_PATH, Device(Arc::clone(state)))
         .serve_at(BAD_DEVICE_PATH, WrongDevice)
         .build()
         .await
         .unwrap()
   }

   #[test]
   fn reads_network_manager_status_and_partial_supported_transports() {
      let bus = PrivateBus::new();
      let fallback = FallbackFixture::new();
      let fallback_paths = fallback.paths();
      zbus::block_on(async {
         let state = Arc::new(ServiceState::default());
         let _service = network_manager(&bus, &state).await;
         let connection = bus.connection().await;
         let status = connection_status_from_connection(Ok(connection.clone()), &fallback_paths)
            .await
            .unwrap();
         assert_eq!(
            status,
            ConnectionStatus {
               connected: true,
               metered: Some(false),
               constrained: Some(false),
               captive_portal: Some(false),
               connection_type: ConnectionType::Wifi,
            }
         );
         assert_eq!(
            supported_connection_types_from_connection(Ok(connection), &fallback_paths)
               .await
               .unwrap(),
            vec![ConnectionType::Wifi]
         );
      });
   }

   #[test]
   fn reads_cellular_roaming_and_preserves_unknown_policy_states() {
      let bus = PrivateBus::new();
      zbus::block_on(async {
         let state = Arc::new(ServiceState::default());
         state
            .device_type
            .store(NM_DEVICE_TYPE_MODEM, Ordering::SeqCst);
         let _manager = network_manager(&bus, &state).await;
         let connection = bus.connection().await;
         // A missing ModemManager must leave roaming unknown, even if unmetered.
         let status = network_manager_connection_status(&connection)
            .await
            .unwrap();
         assert_eq!(status.connection_type, ConnectionType::Cellular);
         assert_eq!(status.constrained, None);
         let _modem = ConnectionBuilder::address(bus.address.as_str())
            .name(MODEM_MANAGER_SERVICE)
            .serve_at(MODEM_PATH, Modem(Arc::clone(&state)))
            .build()
            .await
            .unwrap();
         for (registration, expected) in [
            (MM_MODEM_3GPP_REGISTRATION_STATE_HOME, Some(false)),
            (MM_MODEM_3GPP_REGISTRATION_STATE_ROAMING, Some(true)),
            (MM_MODEM_3GPP_REGISTRATION_STATE_UNKNOWN, None),
            (99, None),
         ] {
            state.registration.store(registration, Ordering::SeqCst);
            assert_eq!(
               network_manager_connection_status(&connection)
                  .await
                  .unwrap()
                  .constrained,
               expected
            );
         }
         state.unreadable_metered.store(true, Ordering::SeqCst);
         let status = network_manager_connection_status(&connection)
            .await
            .unwrap();
         assert_eq!(status.metered, None);
         assert_eq!(status.constrained, None);
      });
   }

   #[test]
   fn rereads_properties_and_resolves_unknown_connectivity_from_global_state() {
      let bus = PrivateBus::new();
      zbus::block_on(async {
         let state = Arc::new(ServiceState::default());
         let _manager = network_manager(&bus, &state).await;
         let connection = bus.connection().await;
         let proxy = dbus_proxy(
            &connection,
            NETWORK_MANAGER_SERVICE,
            NETWORK_MANAGER_PATH,
            NETWORK_MANAGER_INTERFACE,
         )
         .await
         .unwrap();
         for connectivity in [
            NM_CONNECTIVITY_FULL,
            NM_CONNECTIVITY_PORTAL,
            NM_CONNECTIVITY_LIMITED,
            NM_CONNECTIVITY_NONE,
            NM_CONNECTIVITY_FULL,
         ] {
            state.connectivity.store(connectivity, Ordering::SeqCst);
            // No PropertiesChanged signal is emitted: this must read the bus.
            assert_eq!(
               proxy.get_property::<u32>("Connectivity").await.unwrap(),
               connectivity
            );
            let status = network_manager_connection_status(&connection)
               .await
               .unwrap();
            assert_eq!(status.connected, connectivity != NM_CONNECTIVITY_NONE);
            if status.connected {
               assert_eq!(
                  status.constrained,
                  Some(connectivity == NM_CONNECTIVITY_LIMITED)
               );
               assert_eq!(
                  status.captive_portal,
                  Some(connectivity == NM_CONNECTIVITY_PORTAL)
               );
            }
         }
         for metered in [NM_METERED_YES, NM_METERED_NO, NM_METERED_UNKNOWN] {
            state.metered.store(metered, Ordering::SeqCst);
            let status = network_manager_connection_status(&connection)
               .await
               .unwrap();
            let expected = metered_status(metered);
            assert_eq!(status.metered, expected);
            assert_eq!(status.constrained, expected);
         }
         state.metered.store(NM_METERED_NO, Ordering::SeqCst);
         state
            .connectivity
            .store(NM_CONNECTIVITY_UNKNOWN, Ordering::SeqCst);
         let status = network_manager_connection_status(&connection)
            .await
            .unwrap();
         assert!(status.connected);
         assert_eq!(status.captive_portal, None);
         state
            .global_state
            .store(NM_STATE_DISCONNECTED, Ordering::SeqCst);
         assert_eq!(
            network_manager_connection_status(&connection)
               .await
               .unwrap(),
            ConnectionStatus::disconnected()
         );
      });
   }

   #[rstest]
   #[case::disabled(false, false)]
   #[case::unreadable(true, true)]
   fn captive_portal_is_unknown_without_an_enabled_connectivity_check(
      #[case] enabled: bool,
      #[case] unreadable: bool,
   ) {
      let bus = PrivateBus::new();
      zbus::block_on(async {
         let state = Arc::new(ServiceState::default());
         state
            .connectivity_check_enabled
            .store(enabled, Ordering::SeqCst);
         state
            .unreadable_connectivity_check
            .store(unreadable, Ordering::SeqCst);
         let _manager = network_manager(&bus, &state).await;
         let connection = bus.connection().await;
         // An unreadable check state must not fail the status call.
         let status = network_manager_connection_status(&connection)
            .await
            .unwrap();
         assert!(status.connected);
         assert_eq!(status.constrained, Some(false));
         assert_eq!(status.captive_portal, None);
      });
   }

   #[rstest]
   #[case::ipv4(IPV4_ROUTE, "", true)]
   #[case::ipv6("", IPV6_ROUTE, true)]
   #[case::offline("", "", false)]
   fn missing_services_and_connection_failures_use_passive_fallbacks(
      #[case] ipv4_routes: &str,
      #[case] ipv6_routes: &str,
      #[case] connected: bool,
   ) {
      let bus = PrivateBus::new();
      let fallback = FallbackFixture::new();
      fs::write(&fallback.ipv4_routes, ipv4_routes).unwrap();
      fs::write(&fallback.ipv6_routes, ipv6_routes).unwrap();
      let fallback_paths = fallback.paths();
      zbus::block_on(async {
         let connection = bus.connection().await;
         assert!(
            !service_has_owner(&connection, NETWORK_MANAGER_SERVICE)
               .await
               .unwrap()
         );
         for connection in [
            Ok(connection),
            Err(zbus::Error::Failure("connection unavailable".to_owned())),
         ] {
            let status = connection_status_from_connection(connection.clone(), &fallback_paths)
               .await
               .unwrap();
            assert_passive_fallback(&status, connected);
            assert_eq!(
               supported_connection_types_from_connection(connection, &fallback_paths)
                  .await
                  .map_err(|e| e.to_string()),
               Ok(vec![ConnectionType::Ethernet])
            );
         }
      });
   }

   #[test]
   fn invalid_property_signatures_propagate_to_fallbacks() {
      let bus = PrivateBus::new();
      let fallback = FallbackFixture::new();
      let fallback_paths = fallback.paths();
      zbus::block_on(async {
         let _service = ConnectionBuilder::address(bus.address.as_str())
            .name(NETWORK_MANAGER_SERVICE)
            .serve_at(NETWORK_MANAGER_PATH, WrongManager)
            .build()
            .await
            .unwrap();
         let connection = bus.connection().await;
         assert!(matches!(
            network_manager_connection_status(&connection).await,
            Err(zbus::Error::SignatureMismatch(..))
         ));
         assert!(
            network_manager_supported_connection_types(&connection)
               .await
               .is_err()
         );
         let status = connection_status_from_connection(Ok(connection.clone()), &fallback_paths)
            .await
            .unwrap();
         assert_passive_fallback(&status, true);
         assert_eq!(
            supported_connection_types_from_connection(Ok(connection), &fallback_paths)
               .await
               .map_err(|e| e.to_string()),
            Ok(vec![ConnectionType::Ethernet])
         );
      });
   }

   #[test]
   fn stalled_property_reads_time_out_and_use_the_passive_fallback() {
      let bus = PrivateBus::new();
      let fallback = FallbackFixture::new();
      let fallback_paths = fallback.paths();
      zbus::block_on(async {
         let state = Arc::new(ServiceState::default());
         state.stall.store(true, Ordering::SeqCst);
         let _service = network_manager(&bus, &state).await;
         let connection = bus.connection().await;
         let started = Instant::now();
         assert!(matches!(
            network_manager_connection_status(&connection).await,
            Err(zbus::Error::InputOutput(error)) if error.kind() == std::io::ErrorKind::TimedOut
         ));
         assert!(started.elapsed() >= DBUS_METHOD_TIMEOUT);
         assert!(started.elapsed() < Duration::from_secs(5));
         let started = Instant::now();
         let status = connection_status_from_connection(Ok(connection), &fallback_paths)
            .await
            .unwrap();
         assert_passive_fallback(&status, true);
         assert!(started.elapsed() < Duration::from_secs(5));
         let connection = bus.connection().await;
         let started = Instant::now();
         assert_eq!(
            supported_connection_types_from_connection(Ok(connection), &fallback_paths)
               .await
               .map_err(|e| e.to_string()),
            Ok(vec![ConnectionType::Ethernet])
         );
         assert!(started.elapsed() >= DBUS_METHOD_TIMEOUT);
         assert!(started.elapsed() < Duration::from_secs(5));
      });
   }

   #[test]
   fn repeated_and_concurrent_queries_work_on_independent_calling_threads() {
      let bus = PrivateBus::new();
      let fallback = FallbackFixture::new();
      let fallback_paths = fallback.paths();
      let state = Arc::new(ServiceState::default());
      let _service = zbus::block_on(network_manager(&bus, &state));
      std::thread::scope(|scope| {
         let handles: Vec<_> = (0..4)
            .map(|_| {
               scope.spawn(|| {
                  for _ in 0..3 {
                     zbus::block_on(async {
                        let connection = bus.connection().await;
                        let status = connection_status_from_connection(
                           Ok(connection.clone()),
                           &fallback_paths,
                        )
                        .await
                        .unwrap();
                        assert!(status.connected);
                        assert_eq!(status.connection_type, ConnectionType::Wifi);
                        assert_eq!(
                           supported_connection_types_from_connection(
                              Ok(connection),
                              &fallback_paths
                           )
                           .await
                           .unwrap(),
                           vec![ConnectionType::Wifi]
                        );
                     });
                  }
               })
            })
            .collect();
         for handle in handles {
            handle.join().unwrap();
         }
      });
   }

   #[test]
   fn removes_private_bus_socket_directory_on_drop() {
      let directory = {
         let bus = PrivateBus::new();
         let directory = bus.directory.path().to_owned();
         assert!(
            fs::read_dir(&directory).unwrap().any(|entry| entry
               .unwrap()
               .file_type()
               .unwrap()
               .is_socket())
         );
         directory
      };
      assert!(!directory.exists());
   }

   const SHORT_CHECK_INTERVAL: Duration = Duration::from_millis(10);
   // Long enough that a check is not merged with the call before it, so a test
   // can count checks exactly.
   const COUNTED_CHECK_INTERVAL: Duration = Duration::from_millis(300);
   // Long enough that no periodic check runs during a test.
   const LONG_CHECK_INTERVAL: Duration = Duration::from_secs(3600);
   // How long a count must stay put to show that no further call is coming.
   const SETTLE_TIME: Duration = Duration::from_millis(100);

   #[derive(Clone, Copy)]
   enum Setup {
      NoBus,
      NoNetworkManager,
      UnreadableNetworkManager,
      NetworkManager,
   }

   /// The bus address a watcher connects to, and what serves it.
   struct WatchTarget {
      address: String,
      network_manager: Option<Connection>,
      _bus: Option<PrivateBus>,
      _directory: TempDir,
   }

   impl WatchTarget {
      fn new(setup: Setup) -> Self {
         let directory = TempDir::new();
         let bus = match setup {
            Setup::NoBus => None,
            Setup::NoNetworkManager | Setup::UnreadableNetworkManager | Setup::NetworkManager => {
               Some(PrivateBus::new())
            }
         };
         let network_manager = match (setup, &bus) {
            (Setup::UnreadableNetworkManager, Some(bus)) => Some(
               zbus::block_on(
                  ConnectionBuilder::address(bus.address.as_str())
                     .name(NETWORK_MANAGER_SERVICE)
                     .serve_at(NETWORK_MANAGER_PATH, WrongManager)
                     .build(),
               )
               .unwrap(),
            ),
            (Setup::NetworkManager, Some(bus)) => Some(zbus::block_on(network_manager(
               bus,
               &Arc::new(ServiceState::default()),
            ))),
            _ => None,
         };
         let address = match &bus {
            Some(bus) => bus.address.clone(),
            None => unix_socket_address(&directory.path().join("missing")),
         };

         Self {
            address,
            network_manager,
            _bus: bus,
            _directory: directory,
         }
      }
   }

   /// A test's watcher. Dropping it fails the test unless the watcher's drop
   /// ends within a second, so a drop that hangs cannot stall the suite.
   struct BoundedWatcher(Option<ConnectionWatcher>);

   impl BoundedWatcher {
      fn spawn(address: &str, check_interval: Duration, on_change: ChangeCallback) -> Self {
         let watcher = ConnectionWatcher::spawn(
            WatchConfig {
               bus_address: Some(address.to_owned()),
               check_interval,
            },
            on_change,
         )
         .unwrap();

         Self(Some(watcher))
      }
   }

   impl Drop for BoundedWatcher {
      fn drop(&mut self) {
         let Some(watcher) = self.0.take() else {
            return;
         };

         if thread::panicking() {
            // The test has already failed. A second panic would abort the test
            // binary, so the drop runs in the background without a limit.
            thread::spawn(move || drop(watcher));
         } else {
            assert_drops_within_a_second(watcher);
         }
      }
   }

   /// Starts a watcher on `address` that counts its calls.
   fn watch(address: &str, check_interval: Duration) -> (BoundedWatcher, Arc<AtomicUsize>) {
      let calls = Arc::new(AtomicUsize::new(0));
      let counter = Arc::clone(&calls);
      let watcher = BoundedWatcher::spawn(
         address,
         check_interval,
         Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
         }),
      );

      (watcher, calls)
   }

   fn wait_until(condition: impl Fn() -> bool) {
      let deadline = Instant::now() + Duration::from_secs(10);

      while !condition() {
         assert!(Instant::now() < deadline, "condition not reached in time");
         thread::sleep(Duration::from_millis(5));
      }
   }

   /// Waits for `expected` calls, then checks that no other call follows.
   fn wait_for_calls(calls: &AtomicUsize, expected: usize) {
      wait_until(|| calls.load(Ordering::SeqCst) >= expected);
      thread::sleep(SETTLE_TIME);
      assert_eq!(calls.load(Ordering::SeqCst), expected);
   }

   async fn emit_properties_changed(
      service: &Connection,
      interface: &str,
      changed: &[&str],
      invalidated: &[&str],
   ) {
      let emitter = SignalEmitter::new(service, NETWORK_MANAGER_PATH).unwrap();
      let changed: HashMap<&str, Variant<'_>> = changed
         .iter()
         .map(|property| (*property, Variant::from(0_u32)))
         .collect();

      zbus::fdo::Properties::properties_changed(
         &emitter,
         InterfaceName::try_from(interface).unwrap(),
         changed,
         Cow::Borrowed(invalidated),
      )
      .await
      .unwrap();
   }

   async fn emit_connectivity_changed(service: &Connection) {
      let manager = service
         .object_server()
         .interface::<_, Manager>(NETWORK_MANAGER_PATH)
         .await
         .unwrap();

      manager
         .get()
         .await
         .connectivity_changed(manager.signal_emitter())
         .await
         .unwrap();
   }

   /// The unique name of the one connection on the bus other than `peer` and
   /// `service`, which is the watcher's.
   async fn watcher_name(peer: &Connection, service: &Connection) -> String {
      let known = [peer, service].map(|connection| connection.unique_name().unwrap().to_string());
      let names: Vec<String> = DBusProxy::new(peer)
         .await
         .unwrap()
         .list_names()
         .await
         .unwrap()
         .into_iter()
         .map(|name| name.to_string())
         .filter(|name| name.starts_with(':') && !known.contains(name))
         .collect();

      assert_eq!(names.len(), 1, "{names:?}");
      names.into_iter().next().unwrap()
   }

   /// Sends a NetworkManager `PropertiesChanged` from `peer` to the watcher
   /// directly. It matches the watcher's rule in every field the watcher can
   /// check.
   async fn send_properties_changed(peer: &Connection, watcher: &str, changed: &[&str]) {
      let changed: HashMap<&str, Variant<'_>> = changed
         .iter()
         .map(|property| (*property, Variant::from(0_u32)))
         .collect();

      peer
         .emit_signal(
            Some(watcher),
            NETWORK_MANAGER_PATH,
            DBUS_PROPERTIES_INTERFACE,
            "PropertiesChanged",
            &(NETWORK_MANAGER_INTERFACE, changed, Vec::<&str>::new()),
         )
         .await
         .unwrap();
   }

   /// Sends a `NameOwnerChanged` that reports a new NetworkManager owner from
   /// `peer` to the watcher directly.
   async fn send_name_owner_changed(peer: &Connection, watcher: &str) {
      peer
         .emit_signal(
            Some(watcher),
            "/org/freedesktop/DBus",
            DBUS_SERVICE,
            "NameOwnerChanged",
            &(NETWORK_MANAGER_SERVICE, "", ":1.999"),
         )
         .await
         .unwrap();
   }

   #[rstest]
   #[case::connectivity(NETWORK_MANAGER_INTERFACE, &["Connectivity"], &[], true)]
   #[case::connectivity_check_enabled(
      NETWORK_MANAGER_INTERFACE,
      &["ConnectivityCheckEnabled"],
      &[],
      true
   )]
   #[case::state(NETWORK_MANAGER_INTERFACE, &["State"], &[], true)]
   #[case::primary_connection(NETWORK_MANAGER_INTERFACE, &["PrimaryConnection"], &[], true)]
   #[case::metered(NETWORK_MANAGER_INTERFACE, &["Metered"], &[], true)]
   #[case::invalidated(NETWORK_MANAGER_INTERFACE, &[], &["Connectivity"], true)]
   #[case::other_property(NETWORK_MANAGER_INTERFACE, &["Devices"], &[], false)]
   #[case::other_interface(NETWORK_MANAGER_DEVICE_INTERFACE, &["Metered"], &[], false)]
   fn reports_network_manager_property_changes_that_affect_the_status(
      #[case] interface: &str,
      #[case] changed: &[&str],
      #[case] invalidated: &[&str],
      #[case] reported: bool,
   ) {
      let bus = PrivateBus::new();
      let state = Arc::new(ServiceState::default());
      let service = zbus::block_on(network_manager(&bus, &state));
      let (_watcher, calls) = watch(&bus.address, LONG_CHECK_INTERVAL);

      // The first call comes once the subscription is in place.
      wait_for_calls(&calls, 1);
      zbus::block_on(emit_properties_changed(
         &service,
         interface,
         changed,
         invalidated,
      ));
      wait_for_calls(&calls, 1 + usize::from(reported));
      // A status change is still reported afterwards.
      zbus::block_on(emit_connectivity_changed(&service));
      wait_for_calls(&calls, 2 + usize::from(reported));
   }

   #[test]
   fn ignores_signals_sent_to_the_watcher_directly() {
      let bus = PrivateBus::new();
      let state = Arc::new(ServiceState::default());
      let service = zbus::block_on(network_manager(&bus, &state));
      let (_watcher, calls) = watch(&bus.address, LONG_CHECK_INTERVAL);

      wait_for_calls(&calls, 1);
      zbus::block_on(async {
         let peer = bus.connection().await;
         let watcher = watcher_name(&peer, &service).await;

         send_properties_changed(&peer, &watcher, &["Connectivity"]).await;
         send_name_owner_changed(&peer, &watcher).await;
      });
      wait_for_calls(&calls, 1);
      zbus::block_on(emit_connectivity_changed(&service));
      wait_for_calls(&calls, 2);
   }

   #[test]
   fn ignores_property_changes_broadcast_by_other_peers() {
      let bus = PrivateBus::new();
      let state = Arc::new(ServiceState::default());
      let service = zbus::block_on(network_manager(&bus, &state));
      let (_watcher, calls) = watch(&bus.address, LONG_CHECK_INTERVAL);

      wait_for_calls(&calls, 1);
      zbus::block_on(async {
         let peer = bus.connection().await;

         emit_properties_changed(&peer, NETWORK_MANAGER_INTERFACE, &["Connectivity"], &[]).await;
      });
      wait_for_calls(&calls, 1);
      zbus::block_on(emit_connectivity_changed(&service));
      wait_for_calls(&calls, 2);
   }

   #[test]
   fn reports_network_manager_stopping_and_starting() {
      let bus = PrivateBus::new();
      let state = Arc::new(ServiceState::default());
      let service = zbus::block_on(network_manager(&bus, &state));
      let (_watcher, calls) = watch(&bus.address, LONG_CHECK_INTERVAL);

      wait_for_calls(&calls, 1);
      zbus::block_on(service.close()).unwrap();
      wait_for_calls(&calls, 2);
      let service = zbus::block_on(network_manager(&bus, &state));
      wait_for_calls(&calls, 3);
      // The new owner's property changes still arrive.
      zbus::block_on(emit_connectivity_changed(&service));
      wait_for_calls(&calls, 4);
   }

   #[test]
   fn checks_periodically_while_network_manager_is_stopped_and_once_after_it_starts() {
      let bus = PrivateBus::new();
      let state = Arc::new(ServiceState::default());
      let service = zbus::block_on(network_manager(&bus, &state));
      let (_watcher, calls) = watch(&bus.address, COUNTED_CHECK_INTERVAL);

      // One call once the subscription is in place and one follow-up check.
      wait_for_calls(&calls, 2);
      // Its last status signal, sent just before it stops, does not end the
      // checks.
      zbus::block_on(async {
         emit_connectivity_changed(&service).await;
         service.close().await
      })
      .unwrap();
      // Calls as it stops, then a check every interval, which adds more calls
      // than the one follow-up check a NetworkManager taken as present gets.
      wait_until(|| calls.load(Ordering::SeqCst) >= 6);
      let stopped_calls = calls.load(Ordering::SeqCst);
      let _service = zbus::block_on(network_manager(&bus, &state));
      // One call as it starts and one follow-up check, then nothing more. A
      // periodic check can still come while the service starts.
      thread::sleep(COUNTED_CHECK_INTERVAL * 3);
      let started_calls = calls.load(Ordering::SeqCst);
      assert!(started_calls >= stopped_calls + 2);
      thread::sleep(COUNTED_CHECK_INTERVAL * 2);
      assert_eq!(calls.load(Ordering::SeqCst), started_calls);
   }

   #[test]
   fn checks_periodically_after_network_manager_stops_without_a_signal() {
      let bus = PrivateBus::new();
      let state = Arc::new(ServiceState::default());
      let service = zbus::block_on(network_manager(&bus, &state));
      let (_watcher, calls) = watch(&bus.address, COUNTED_CHECK_INTERVAL);

      // One call once the subscription is in place and one follow-up check,
      // after which no check is due.
      wait_for_calls(&calls, 2);
      zbus::block_on(service.close()).unwrap();
      // One call as it stops, then a check every interval.
      wait_until(|| calls.load(Ordering::SeqCst) >= 5);
   }

   #[rstest]
   #[case::no_network_manager(Setup::NoNetworkManager)]
   #[case::unreadable_network_manager(Setup::UnreadableNetworkManager)]
   #[case::no_bus(Setup::NoBus)]
   fn checks_periodically_while_the_status_comes_from_the_passive_fallback(#[case] setup: Setup) {
      let target = WatchTarget::new(setup);
      let (_watcher, calls) = watch(&target.address, SHORT_CHECK_INTERVAL);

      wait_until(|| calls.load(Ordering::SeqCst) >= 5);
   }

   #[test]
   fn a_status_signal_does_not_end_the_checks_for_a_network_manager_that_does_not_answer() {
      let target = WatchTarget::new(Setup::UnreadableNetworkManager);
      let (_watcher, calls) = watch(&target.address, COUNTED_CHECK_INTERVAL);

      wait_until(|| calls.load(Ordering::SeqCst) >= 2);
      zbus::block_on(emit_properties_changed(
         target.network_manager.as_ref().unwrap(),
         NETWORK_MANAGER_INTERFACE,
         &["Connectivity"],
         &[],
      ));
      // More calls than the one for the signal and the one follow-up check that a
      // NetworkManager that answers gets.
      let expected = calls.load(Ordering::SeqCst) + 4;

      wait_until(|| calls.load(Ordering::SeqCst) >= expected);
   }

   #[test]
   fn a_later_answer_ends_the_checks_for_a_network_manager_that_did_not_answer() {
      // Long enough for the service to answer again before the next check.
      const CHECK_INTERVAL: Duration = Duration::from_millis(800);

      let bus = PrivateBus::new();
      let state = Arc::new(ServiceState::default());
      state.stall.store(true, Ordering::SeqCst);
      let _service = zbus::block_on(network_manager(&bus, &state));
      let (_watcher, calls) = watch(&bus.address, CHECK_INTERVAL);

      wait_until(|| calls.load(Ordering::SeqCst) >= 2);
      state.stall.store(false, Ordering::SeqCst);
      // The next check, which it answers without a signal, is the last.
      wait_until(|| calls.load(Ordering::SeqCst) >= 3);
      thread::sleep(CHECK_INTERVAL * 2);
      assert_eq!(calls.load(Ordering::SeqCst), 3);
   }

   #[test]
   fn reconnects_when_the_bus_connection_ends() {
      let mut bus = PrivateBus::new();
      let (_watcher, calls) = watch(&bus.address, LONG_CHECK_INTERVAL);

      wait_for_calls(&calls, 1);
      bus.restart();
      // One call as the connection ends, and one once the new subscription
      // is in place.
      wait_for_calls(&calls, 3);
      let state = Arc::new(ServiceState::default());
      let _service = zbus::block_on(network_manager(&bus, &state));
      wait_for_calls(&calls, 4);
   }

   #[rstest]
   #[case::network_manager(Setup::NetworkManager)]
   #[case::no_network_manager(Setup::NoNetworkManager)]
   #[case::no_bus(Setup::NoBus)]
   fn dropping_the_watcher_does_not_wait_for_a_signal_or_check(#[case] setup: Setup) {
      let target = WatchTarget::new(setup);
      let (watcher, calls) = watch(&target.address, LONG_CHECK_INTERVAL);

      wait_for_calls(&calls, 1);
      // Fails unless the drop ends within a second.
      drop(watcher);
   }

   #[rstest]
   #[case::no_network_manager(Setup::NoNetworkManager)]
   #[case::no_bus(Setup::NoBus)]
   fn reports_nothing_after_the_watcher_is_dropped(#[case] setup: Setup) {
      let target = WatchTarget::new(setup);
      let (watcher, calls) = watch(&target.address, SHORT_CHECK_INTERVAL);

      wait_until(|| calls.load(Ordering::SeqCst) >= 3);
      drop(watcher);
      // A call already in progress can still finish after the drop. The thread
      // that makes the calls then ends and drops the callback, so no other call
      // can follow.
      wait_until(|| Arc::strong_count(&calls) == 1);
   }

   #[test]
   fn checks_again_after_the_last_network_manager_signal() {
      let bus = PrivateBus::new();
      let state = Arc::new(ServiceState::default());
      let service = zbus::block_on(network_manager(&bus, &state));
      let (_watcher, calls) = watch(&bus.address, COUNTED_CHECK_INTERVAL);

      // One call once the subscription is in place and one follow-up check.
      wait_for_calls(&calls, 2);
      zbus::block_on(emit_connectivity_changed(&service));
      // One call for the signal and one follow-up check, then nothing more
      // while NetworkManager stays quiet.
      wait_until(|| calls.load(Ordering::SeqCst) >= 4);
      thread::sleep(COUNTED_CHECK_INTERVAL * 2);
      assert_eq!(calls.load(Ordering::SeqCst), 4);
   }

   #[test]
   fn other_network_manager_signals_do_not_postpone_the_follow_up_check() {
      let bus = PrivateBus::new();
      let state = Arc::new(ServiceState::default());
      let service = zbus::block_on(network_manager(&bus, &state));
      let (_watcher, calls) = watch(&bus.address, COUNTED_CHECK_INTERVAL);

      // One call once the subscription is in place and one follow-up check.
      wait_for_calls(&calls, 2);
      zbus::block_on(emit_connectivity_changed(&service));
      wait_until(|| calls.load(Ordering::SeqCst) >= 3);
      let deadline = Instant::now() + Duration::from_secs(10);

      // Another root property keeps changing more often than the interval.
      while calls.load(Ordering::SeqCst) < 4 {
         assert!(
            Instant::now() < deadline,
            "the follow-up check did not come"
         );
         zbus::block_on(emit_properties_changed(
            &service,
            NETWORK_MANAGER_INTERFACE,
            &["Devices"],
            &[],
         ));
         thread::sleep(COUNTED_CHECK_INTERVAL / 3);
      }
      wait_for_calls(&calls, 4);
   }

   #[test]
   fn a_callback_can_read_the_status() {
      let target = WatchTarget::new(Setup::NoNetworkManager);
      let fallback = Arc::new(FallbackFixture::new());
      let reads: Arc<Mutex<Vec<Option<ConnectionStatus>>>> = Arc::default();
      let callback = {
         let address = target.address.clone();
         let fallback = Arc::clone(&fallback);
         let reads = Arc::clone(&reads);

         Arc::new(move || {
            // Reading starts a D-Bus runtime, which must not be nested in the
            // watcher's own.
            let read = catch_unwind(|| {
               zbus::block_on(async {
                  connection_status_from_connection(
                     bus_connection(ConnectionBuilder::address(address.as_str())).await,
                     &fallback.paths(),
                  )
                  .await
               })
            });
            reads.lock().unwrap().push(read.ok().and_then(Result::ok));
         })
      };
      let _watcher = BoundedWatcher::spawn(&target.address, SHORT_CHECK_INTERVAL, callback);

      wait_until(|| reads.lock().unwrap().len() >= 3);

      for read in reads.lock().unwrap().iter() {
         assert_passive_fallback(read.as_ref().expect("the read failed"), true);
      }
   }

   #[test]
   fn a_panicking_callback_does_not_stop_later_notifications() {
      let target = WatchTarget::new(Setup::NoBus);
      let calls = Arc::new(AtomicUsize::new(0));
      let callback = {
         let calls = Arc::clone(&calls);

         Arc::new(move || {
            if calls.fetch_add(1, Ordering::SeqCst) == 0 {
               panic!("the first call panics");
            }
         })
      };
      let _watcher = BoundedWatcher::spawn(&target.address, SHORT_CHECK_INTERVAL, callback);

      wait_until(|| calls.load(Ordering::SeqCst) >= 3);
   }

   #[test]
   fn merges_notifications_made_before_a_call_starts() {
      let (started, call_started) = mpsc::channel();
      let (release, released) = mpsc::channel::<()>();
      let calls = Arc::new(AtomicUsize::new(0));
      let callback = {
         let calls = Arc::clone(&calls);
         let started = Mutex::new(started);
         let released = Mutex::new(released);

         Arc::new(move || {
            calls.fetch_add(1, Ordering::SeqCst);
            let _ = started.lock().unwrap().send(());
            let _ = released.lock().unwrap().recv();
         })
      };
      let notifier = ChangeNotifier::spawn(callback).unwrap();

      notifier.notify();
      call_started.recv_timeout(Duration::from_secs(10)).unwrap();

      // Made while the first call runs, so one more call follows them all.
      for _ in 0..3 {
         notifier.notify();
      }
      release.send(()).unwrap();
      call_started.recv_timeout(Duration::from_secs(10)).unwrap();
      release.send(()).unwrap();
      thread::sleep(SETTLE_TIME);
      assert_eq!(calls.load(Ordering::SeqCst), 2);
      notifier.stop();
   }

   #[test]
   fn dropping_the_watcher_does_not_wait_for_a_blocked_callback() {
      let target = WatchTarget::new(Setup::NoBus);
      let lock = Arc::new(Mutex::new(()));
      let (started, callback_started) = mpsc::channel();
      let callback = {
         let lock = Arc::clone(&lock);
         let started = Mutex::new(started);

         Arc::new(move || {
            let _ = started.lock().unwrap().send(());
            let _guard = lock.lock().unwrap();
         })
      };
      let guard = lock.lock().unwrap();
      let watcher = BoundedWatcher::spawn(&target.address, SHORT_CHECK_INTERVAL, callback);

      callback_started
         .recv_timeout(Duration::from_secs(10))
         .unwrap();
      // Fails unless the drop ends within a second.
      drop(watcher);
      drop(guard);
   }

   #[test]
   fn a_callback_can_drop_its_own_watcher() {
      let target = WatchTarget::new(Setup::NoBus);
      let slot: Arc<Mutex<Option<ConnectionWatcher>>> = Arc::default();
      let calls = Arc::new(AtomicUsize::new(0));
      let (dropped, drop_ended) = mpsc::channel();
      let callback = {
         let slot = Arc::clone(&slot);
         let calls = Arc::clone(&calls);
         let dropped = Mutex::new(dropped);

         Arc::new(move || {
            calls.fetch_add(1, Ordering::SeqCst);
            let watcher = slot.lock().unwrap().take();

            // Drops the watcher from inside its own callback.
            if let Some(watcher) = watcher {
               drop(watcher);
               let _ = dropped.lock().unwrap().send(());
            }
         })
      };
      let watcher = ConnectionWatcher::spawn(
         WatchConfig {
            bus_address: Some(target.address.clone()),
            check_interval: SHORT_CHECK_INTERVAL,
         },
         callback,
      )
      .unwrap();

      *slot.lock().unwrap() = Some(watcher);
      drop_ended
         .recv_timeout(Duration::from_secs(10))
         .expect("the drop in the callback did not end");
      thread::sleep(SETTLE_TIME);
      let calls_after_drop = calls.load(Ordering::SeqCst);
      thread::sleep(SETTLE_TIME);
      assert_eq!(calls.load(Ordering::SeqCst), calls_after_drop);
   }
}
