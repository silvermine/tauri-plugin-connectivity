# iOS Connectivity Manual Testing

Manual iOS scenarios for exercising the native iOS backend under
`ios/Sources`.

The iOS implementation uses `NWPathMonitor` to observe the current default
network path. It reports connected when the latest `NWPath` has status
`.satisfied`, `metered` from `NWPath.isExpensive`, and `constrained` from
`NWPath.isConstrained`. A path that is not satisfied reports
`connected: false`, `metered: false`, `constrained: false`,
`captivePortal: false` and `connectionType: "unknown"`, whatever flags it
carries. The status, including
the connection type (wifi → ethernet → cellular → unknown), is mapped by the
pure `IosConnectivityMapper` seam, which is unit tested in the
`ios/ConnectivityCore` package.

iOS has no public captive portal signal, so `captivePortal` is `null` while
connected and `false` when disconnected. The examples below leave it out.

## Automated Tests

The status and connection-type mapping has unit tests that run without a
device or simulator:

```sh
cd ios/ConnectivityCore
swift test
```

## Reference Links

| Item | Link |
| ---- | ---- |
| Tauri iOS prerequisites | <https://v2.tauri.app/start/prerequisites/> |
| Tauri mobile plugin development | <https://v2.tauri.app/develop/plugins/develop-mobile/> |
| `NWPathMonitor` API | <https://developer.apple.com/documentation/network/nwpathmonitor> |
| `NWPath` API | <https://developer.apple.com/documentation/network/nwpath> |
| `NWInterface.InterfaceType` API | <https://developer.apple.com/documentation/network/nwinterface/interfacetype> |

## Scenario Coverage

| Scenario | Status | Expected result |
| -------- | ------ | --------------- |
| Wi-Fi connected | Not tested | `connected: true`, `connectionType: "wifi"` |
| Cellular connected | Not tested | `connected: true`, `connectionType: "cellular"` |
| Airplane mode | Not tested | disconnected |
| Cellular data off for the app | Not tested | disconnected, with `metered: false` and `connectionType: "unknown"` |
| Expensive (cellular/personal hotspot) network | Not tested | `metered: true` |
| Low Data Mode | Not tested | `constrained: true` |
| USB / Thunderbolt Ethernet | Not tested | `connectionType: "ethernet"` |
| Connectivity check immediately on launch | Not tested | the real status, or "not known yet" before the first path update; never a made-up disconnected status |
| Supported transport classes on Wi-Fi + Cellular | Not tested | `supportedConnectionTypes()` returns `["wifi", "cellular"]` |
| Supported transport classes in Airplane Mode | Not tested | `supportedConnectionTypes()` returns `[]` |
| VPN over Wi-Fi | Not tested | connected; transport can be `unknown` and supported types can be empty when only the tunnel is exposed |

## Base Test Setup

Use a checkout of this repository with the iOS branch selected.

```sh
npm install
npm test
```

A physical device or the iOS Simulator can be used. The Simulator inherits the
Mac's network, so cellular-only scenarios require a physical device.

## Example App

Initialize iOS for the example app if `src-tauri/gen/apple` is not already
present:

```sh
cd examples/tauri-app
npm run tauri ios init
```

Run the example app:

```sh
cd examples/tauri-app
npm run tauri ios dev
```

For each scenario, press `Refresh status` in the example app and record the
`Raw response`.

## Manual Scenarios

### Wi-Fi Connected

1. Disable cellular data if the device allows it.
2. Connect to Wi-Fi.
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

### Cellular Connected

1. Disconnect Wi-Fi.
2. Enable cellular data.
3. Run or refresh the example app.

Expected response:

```json
{
   "connected": true,
   "metered": true,
   "constrained": false,
   "connectionType": "cellular"
}
```

`metered` reflects `NWPath.isExpensive`, which iOS sets for cellular and
Personal Hotspot connections.

### Low Data Mode

1. Open `Settings > Wi-Fi` (or `Settings > Cellular > Cellular Data Options`).
2. Enable `Low Data Mode` for the active network.
3. Run or refresh the example app.

Expected response:

```json
{
   "connected": true,
   "constrained": true
}
```

`constrained` reflects `NWPath.isConstrained`, which iOS sets when Low Data Mode
is active.

### Airplane Mode

1. Enable airplane mode.
2. Make sure Wi-Fi and cellular data are off.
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

### Cellular Data Off For The App

1. Disconnect Wi-Fi and keep cellular data on.
2. In `Settings > Cellular`, turn cellular data off for the example app.
3. Run or refresh the example app.

Expected response, the same as in airplane mode:

```json
{
   "connected": false,
   "metered": false,
   "constrained": false,
   "connectionType": "unknown"
}
```

The path is not satisfied, although it can still list the cellular interface
or report itself as expensive. Those flags do not appear in the status.

Turn cellular data back on for the example app afterwards.

### Connectivity Check Immediately On Launch

`NWPathMonitor` delivers its first path update asynchronously after `start()`.
The plugin starts the monitor when it loads, so the update has normally
arrived before the example app queries the status. Until it arrives, the
plugin answers at once without a status: `connectionStatus()` rejects with
`connection status is not known yet`, and `supportedConnectionTypes()` with
`supported connection types are not known yet`.

1. Connect the device to Wi-Fi, then fully quit and relaunch the example app.

   Expected: the status panel shows the Wi-Fi status. If the app queried
   before the first path update, it shows
   `The connection status is not known yet.` instead, with
   `connection status is not known yet` as the details. If only the
   supported types were read before it, `Supported Connection Types` shows
   `unavailable` and the plain note
   `supported connection types are not known yet`.
   Either way, the app does not pause at launch.

2. Press `Refresh`, or `Try again` if the app showed that the status is not
   known yet.

   Expected: the Wi-Fi status.

An online device must never report `connected: false` at launch.

#### Delay The First Update

The example app rarely queries early enough to see the "not known yet" answers.
To see them every time, delay the path monitor's updates in a local build that
you do not commit: in `init()` in `ios/Sources/ConnectivityPlugin.swift`, make
the path update handler wait 10 seconds before it stores the path.

```swift
monitor.pathUpdateHandler = { [weak self] path in
   Thread.sleep(forTimeInterval: 10)
   guard let self else { return }
```

Then, connected to Wi-Fi:

1. Start the example app.

   Expected: the status panel shows `The connection status is not known yet.`
   as plain text rather than as a failure, with
   `connection status is not known yet` as the details. Details that start
   with `connection status detection failed` and contain `NOT_YET_KNOWN` mean
   that the plugin did not recognize the answer.

2. Wait until 10 seconds have passed since the app started, then press
   `Try again`.

   Expected: the Wi-Fi status and its supported connection types.

Revert the change afterwards.

### Supported Connection Types

1. Connect Wi-Fi and keep cellular data enabled.
2. Run or refresh the example app.

Expected `supportedConnectionTypes()` response:

```json
["wifi", "cellular"]
```

The array is built by `IosConnectivityMapper.supportedConnectionTypes` from
the interface types in `NWPath.availableInterfaces` on the current satisfied
path, so it lists only transports available to that path and omits `unknown`.
In Airplane Mode the path is not satisfied and the array is empty.

### VPN Over Wi-Fi

1. Connect the device to Wi-Fi.
2. Enable a VPN that routes all traffic through its tunnel.
3. Run or refresh the example app.

The path can expose only the VPN tunnel as `.other`, hiding the underlying
Wi-Fi interface. In that case the connection remains usable, but
`connectionType` is `"unknown"` and `supportedConnectionTypes()` returns `[]`.
The empty array describes the interfaces visible on the current path; it does
not mean the physical Wi-Fi link is unavailable.
