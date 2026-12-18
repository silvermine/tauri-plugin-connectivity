# macOS Connectivity Manual Testing

Manual macOS scenarios for exercising
`crates/connectivity/src/platform/macos.rs`.

The macOS backend keeps a process-lifetime `NWPathMonitor` and caches the latest
path update. It reports connected only for a satisfied path, derives metered
and constrained flags from that path, and uses the first interface in Apple's
preference order as `connectionType`.

macOS has no public captive portal signal, so `captivePortal` is `null` while
connected and `false` when disconnected. The examples below leave it out.

`supportedConnectionTypes()` enumerates the interfaces available to the current
satisfied path. It does not inventory inactive network hardware. Whenever the
path is disconnected, it returns an empty array.

Before the first monitor update, the backend has no status to report, so
queries fail at once, without waiting: `connectionStatus()` rejects with
`connection status is not known yet`, and `supportedConnectionTypes()` with
`supported connection types are not known yet`.

## Automated Checks

Run the Rust checks before manual testing:

```sh
cargo test --workspace --lib
```

## Reference Links

| Item | Link |
| ---- | ---- |
| Tauri prerequisites | <https://v2.tauri.app/start/prerequisites/> |
| `NWPathMonitor` API | <https://developer.apple.com/documentation/network/nwpathmonitor> |
| `NWPath` API | <https://developer.apple.com/documentation/network/nwpath> |
| `nw_path_enumerate_interfaces` API | <https://developer.apple.com/documentation/network/nw_path_enumerate_interfaces(_:_:)> |

## Scenario Coverage

| Scenario | Status | Expected result |
| -------- | ------ | --------------- |
| Wi-Fi connected | Not tested | `connected: true`, `connectionType: "wifi"` |
| Ethernet connected | Not tested | `connected: true`, `connectionType: "ethernet"` |
| Disconnected | Not tested | disconnected status and empty supported types |
| Personal Hotspot | Not tested | `metered: true` when macOS marks the path expensive |
| Low Data Mode | Not tested | `constrained: true` |
| Wi-Fi and Ethernet available | Not tested | preferred interface is the connection type; both can appear in supported types |
| VPN over Wi-Fi | Not tested | transport can be `unknown` and supported types can be empty when only the tunnel is exposed |
| Query immediately on launch | Not tested | the real status, or "not known yet" before the first path update; never a made-up disconnected status |

## Base Test Setup

Install the root and example dependencies:

```sh
npm install
cd examples/tauri-app
npm install
```

Run the desktop example app:

```sh
cd examples/tauri-app
npm run dev
```

For each scenario, press `Refresh status` in the example app and record the
`Raw response`.

## Manual Scenarios

### Wi-Fi Connected

1. Disconnect Ethernet.
2. Connect to a Wi-Fi network.
3. Run or refresh the example app.

Expected response:

```json
{
   "connected": true,
   "metered": false,
   "constrained": false,
   "connectionType": "wifi"
}
```

Expected `supportedConnectionTypes()` response:

```json
["wifi"]
```

### Ethernet Connected

1. Connect Ethernet.
2. Disable Wi-Fi.
3. Run or refresh the example app.

Expected response:

```json
{
   "connected": true,
   "connectionType": "ethernet"
}
```

Expected `supportedConnectionTypes()` response:

```json
["ethernet"]
```

### Disconnected

1. Disable Wi-Fi.
2. Disconnect Ethernet and any active VPN.
3. Run or refresh the example app.

Expected response:

```json
{
   "connected": false,
   "metered": false,
   "constrained": false,
   "connectionType": "unknown"
}
```

Expected `supportedConnectionTypes()` response:

```json
[]
```

### Wi-Fi And Ethernet Available

1. Connect both Wi-Fi and Ethernet.
2. Run or refresh the example app.

`connectionType` should identify the first interface in the path's preference
order. `supportedConnectionTypes()` can include both `"wifi"` and `"ethernet"`
because it enumerates every known interface available to the satisfied path.

### Personal Hotspot And Low Data Mode

1. Connect through a Personal Hotspot and check whether `metered` becomes
   `true`.
2. Enable Low Data Mode for the active network and check whether `constrained`
   becomes `true`.

These values reflect `nw_path_is_expensive` and `nw_path_is_constrained`; macOS
decides the flags for the current path.

### VPN Over Wi-Fi

1. Connect to Wi-Fi.
2. Enable a VPN that routes all traffic through its tunnel.
3. Run or refresh the example app.

The path can expose only a tunnel interface that maps to `unknown`, hiding the
underlying Wi-Fi interface. In that case the connection remains usable, but
`connectionType` is `"unknown"` and `supportedConnectionTypes()` returns `[]`.

### Query Immediately On Launch

The monitor callback is asynchronous. The plugin starts the monitor when it
initializes, so its first update has normally arrived before the example app
queries the status. A query made before that update gets no status.

1. Connect to Wi-Fi, then fully quit and relaunch the example app.

   Expected: the status panel shows the Wi-Fi status. If the app queried
   before the first path update, it shows
   `The connection status is not known yet.` instead, with
   `connection status is not known yet` as the details. If only the
   supported types were read before it, `Supported Connection Types` shows
   `unavailable` and the plain note
   `supported connection types are not known yet`.

2. Press `Refresh`, or `Try again` if the app showed that the status is not
   known yet.

   Expected: the Wi-Fi status.

#### Delay The First Update

The example app rarely queries early enough to see the "not known yet" answers.
To see them every time, delay the path monitor's updates in a local build that
you do not commit: in `create_monitor` in
`crates/connectivity/src/platform/macos.rs`, make the path update handler wait
10 seconds before it stores the path.

```rust
let handler = RcBlock::new(move |path: NwPath| {
   std::thread::sleep(std::time::Duration::from_secs(10));
   store_connectivity(&handler_cache, read_connectivity(path));
```

Then, connected to Wi-Fi:

1. Start the example app.

   Expected: the status panel shows `The connection status is not known yet.`
   as plain text rather than as a failure, with
   `connection status is not known yet` as the details. The terminal shows
   `DEBUG` lines that say `the connection status is not known yet`, and no
   `WARN` line about it.

2. Wait until 10 seconds have passed since the app started, then press
   `Try again`.

   Expected: the Wi-Fi status.

Revert the change afterwards.

#### Read From A Program

To check the crate without a Tauri app, create a binary crate outside this
checkout that depends on the checkout under test:

```toml
[dependencies]
connectivity = { path = "<checkout>/crates/connectivity" }
```

Run this program in it. It reads the status as soon as it starts:

```rust,no_run
fn main() {
   println!("{:?}", connectivity::connection_status());
   std::thread::sleep(std::time::Duration::from_millis(100));
   println!("{:?}", connectivity::connection_status());
}
```

Expected, over a few runs while online: the first line is either
`Err(NotYetKnown)` or the real status, and the second line is always the real
status. Neither line is a `connected: false` status, and the first line appears
at once.
