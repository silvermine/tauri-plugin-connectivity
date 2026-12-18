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
| Connection status changes | Not tested | one `Status Changes` entry per real change, none for repeats |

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

   Expected: the status panel shows the Wi-Fi status and its supported
   connection types, reported by `onConnectionStatusChanged()`. If the app
   queried before the first path update, the panel can show
   `The connection status is not known yet.` until then, or, if only the
   supported types were read before it, `unavailable` supported types with the
   plain note `supported connection types are not known yet`. This is usually
   too brief to see; [Delay The First Update](#delay-the-first-update) makes it
   last. The first `Status Changes` entry is the Wi-Fi status, with no
   `connected: false` entry before it.

2. Press `Refresh`.

   Expected: the Wi-Fi status, read with `connectionStatus()`.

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
   `connection status is not known yet` as the details. `Status Changes` has
   no entry and no error. The terminal shows `DEBUG` lines that say
   `the connection status is not known yet`, and no `WARN` line about it.

2. Wait until 10 seconds have passed since the app started, without pressing
   anything.

   Expected: `Status Changes` gets its first entry, the Wi-Fi status, with no
   `connected: false` entry before it. At the same time, the status panel
   shows the Wi-Fi status and its supported connection types, reported by
   `onConnectionStatusChanged()` at the time of that entry.

3. Press `Refresh`.

   Expected: the Wi-Fi status, read with `connectionStatus()`, and no new
   `Status Changes` entry.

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

### Connection Status Changes

The example app calls `onConnectionStatusChanged()` when it starts and lists
each status it receives under `Status Changes`, newest first. The status panel
shows each of these statuses as it arrives, and what `Refresh` reads until the
next one arrives; the line under its heading says which of the two it shows. The
first entry is the status at startup. Each later entry must differ from the entry
before it in at least one field.

Each `NWPathMonitor` update makes the plugin read the cached status again, and
only a changed status adds an entry. Pressing `Refresh` never adds one.

1. Connect to Wi-Fi with Ethernet disconnected, then start the example app.

   Expected: one entry, `connected: true, type: wifi`, with no
   `connected: false` entry before it, even when the app subscribed before the
   first path update.

2. Press `Refresh` several times.

   Expected: no new entry.

3. Turn Wi-Fi off.

   Expected: one new entry, `connected: false, type: unknown`, without pressing
   `Refresh`.

4. Turn Wi-Fi back on.

   Expected: one new entry, `connected: true, type: wifi`, once macOS joins the
   network.

5. Connect Ethernet while Wi-Fi stays on.

   Expected: a new entry with `type: ethernet` if Ethernet becomes the
   preferred interface; otherwise, no entry.

6. Enable Low Data Mode for the active network, then disable it.

   Expected: one entry with `constrained: true`, then one with
   `constrained: false`.

7. Renew the DHCP lease of the active network from its `TCP/IP` details in
   `System Settings > Network`.

   The path monitor can report an update for this, but the status does not
   change. Expected: no new entry.

8. Reload the page: right-click it, choose `Inspect Element`, and run
   `location.reload()` in the console of the Web Inspector. Then repeat steps
   3 and 4.

   Expected: `Status Changes` starts again with one entry, the current status,
   and steps 3 and 4 add their entries once each, as before the reload.

9. Press `Stop watching`, then repeat step 3. Press `Watch`, then repeat
   step 4.

   Expected: step 3 adds no entry. Pressing `Watch` adds one entry with the
   current status, the same as step 3's entry, and step 4 adds its entry as
   before.

A transition can pass through an intermediate state, for example disconnected
while switching networks. Each such state is its own entry. If an entry repeats
the one before it, or a real change produces no entry after a few seconds,
record the steps and the `Status Changes` log.
