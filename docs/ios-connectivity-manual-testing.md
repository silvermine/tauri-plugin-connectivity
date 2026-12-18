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
| Connection status changes | Not tested | one `Status Changes` entry per real change, none for repeats |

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
or report itself as expensive. Those flags do not appear in the status, so
`Status Changes` gets one `connected: false` entry and no more while cellular
data stays off for the app.

Turn cellular data back on for the example app afterwards.

### Connectivity Check Immediately On Launch

`NWPathMonitor` delivers its first path update asynchronously after `start()`.
The plugin starts the monitor when it loads, so the update has normally
arrived before the example app queries the status. Until it arrives, the
plugin answers at once without a status: `connectionStatus()` rejects with
`connection status is not known yet`, `supportedConnectionTypes()` with
`supported connection types are not known yet`, and
`onConnectionStatusChanged()` resolves and calls its handler when the first
status arrives.

1. Connect the device to Wi-Fi, then fully quit and relaunch the example app.

   Expected: the status panel shows the Wi-Fi status and its supported
   connection types, reported by `onConnectionStatusChanged()`. If the app
   queried before the first path update, the panel can show
   `The connection status is not known yet.` until then, or, if only the
   supported types were read before it, `unavailable` supported types with the
   plain note `supported connection types are not known yet`. This is usually
   too brief to see; [Delay The First Update](#delay-the-first-update) makes it
   last. The first `Status Changes` entry is the Wi-Fi status, with no
   `connected: false` entry before it, and the app does not pause at launch.

2. Press `Refresh`.

   Expected: the Wi-Fi status, read with `connectionStatus()`.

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
   that the plugin did not recognize the answer. `Status Changes` has no entry
   and no error.

2. Wait until 10 seconds have passed since the app started, without pressing
   anything.

   Expected: `Status Changes` gets its first entry, the Wi-Fi status, with no
   `connected: false` entry before it. At the same time, the status panel
   shows the Wi-Fi status and its supported connection types, reported by
   `onConnectionStatusChanged()` at the time of that entry.

3. Press `Refresh`.

   Expected: the Wi-Fi status and its supported connection types, read with
   `connectionStatus()`, and no new `Status Changes` entry.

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

### Connection Status Changes

The example app calls `onConnectionStatusChanged()` when it starts and lists
each status it receives under `Status Changes`, newest first. The status panel
shows each of these statuses as it arrives, and what `Refresh` reads until the
next one arrives; the line under its heading says which of the two it shows. The
first entry is the status at startup. Each later entry must differ from the entry
before it in at least one field.

On iOS, entries follow the `NWPathMonitor` path updates. Pressing `Refresh`
reads the status but never adds an entry.

1. Connect to Wi-Fi with cellular data on, then start the example app.

   Expected: one entry, `connected: true, type: wifi`, with no
   `connected: false` entry before it.

2. Press `Refresh` several times.

   Expected: no new entry.

3. Turn Wi-Fi off in `Settings > Wi-Fi`.

   Expected: one new entry, `connected: true, type: cellular, metered: true`,
   without pressing `Refresh`.

4. Turn Wi-Fi back on.

   Expected: one new entry, `type: wifi`, once the device joins the network.

5. In Control Center, enable airplane mode, make sure Wi-Fi is off, then disable
   airplane mode. Turn Wi-Fi back on if it stays off.

   Expected: one entry with `connected: false, type: unknown`, then one for each
   network that is restored.

6. Enable Low Data Mode for the active network, return to the app, then disable
   it and return to the app again. iOS suspends the app while Settings is open.

   Expected: one entry with `constrained: true`, then one with
   `constrained: false`.

7. Renew the DHCP lease from `Settings > Wi-Fi > (i) > Renew Lease`.

   The path monitor can report an update for this, but the status does not
   change. Expected: no new entry.

8. Send the app to the background, enable and disable airplane mode, then
   return to the app.

   Expected: the newest entry matches what `Refresh` reports.

9. Reload the page: on the Mac, open the example app's page from the device's
   entry in Safari's `Develop` menu, and run `location.reload()` in the
   console of the Web Inspector. On a device, turn on
   `Settings > Safari > Advanced > Web Inspector` first. Then repeat step 5.

   Expected: `Status Changes` starts again with one entry, the current status,
   and step 5 adds its entries once each, as before the reload.

10. Press `Stop watching`, then enable airplane mode. A few seconds later,
    press `Watch`, then disable airplane mode.

    Expected: enabling airplane mode adds no entry. Pressing `Watch` adds one
    entry with the current status, `connected: false, type: unknown`, and
    disabling airplane mode adds one with the restored network.

The Simulator follows the Mac's network and has no cellular. There, turn the
Mac's Wi-Fi off and on, with no other Mac network connected, instead of steps 3
to 5, and in steps 9 and 10. Expected: one entry with `connected: false`, then
one with `connected: true`.

A transition can pass through an intermediate state, for example disconnected
while switching networks. Each such state is its own entry. If an entry repeats
the one before it, or a real change produces no entry after a few seconds,
record the steps and the `Status Changes` log.
