# Android Connectivity Manual Testing

Manual Android scenarios for exercising the native Android backend under
`android/src/main/java`.

The Android implementation uses `ConnectivityManager.activeNetwork` and
`NetworkCapabilities` to read the current default network. It reports connected
when the active network has `NET_CAPABILITY_INTERNET`. A network without
`NET_CAPABILITY_VALIDATED` is not reported as constrained, because Android also
drops that capability on networks that carry traffic. A captive portal that
Android detects is reported as `captivePortal: true` from
`NET_CAPABILITY_CAPTIVE_PORTAL`. The examples show `captivePortal` only in the
scenarios that test it.

Connection status changes come from `ConnectionStatusObserver.kt`. On
Android 7 (API 24) and later, it uses `registerDefaultNetworkCallback` and
derives the status from the callback arguments. Android reports the loss of the
default network before the network that replaces it, so the status after
`onLost` is sent 500 ms after the latest loss. A handover from Wi-Fi to cellular
then reports no disconnected status in between when mobile data stays connected
on Wi-Fi (Developer options > Mobile data always active, on by default from
Android 8). From Android 10 (API 29), `onBlockedStatusChanged` makes it report
disconnected while the app is blocked from the network. An
`ACTION_RESTRICT_BACKGROUND_CHANGED` receiver sends the status again when Data
Saver is toggled. A toggle within 500 ms after a loss is reported by the send
after that loss. On Android 6 (API 23), it uses
`registerNetworkCallback` for networks with `NET_CAPABILITY_INTERNET`, VPNs
included, and sends the queried status on each callback. After `onLost`, it
queries again one second later, because Android 6 picks the next default
network only after it reports the loss, and sends no callback when a network it
already reported becomes the default.

Before Android 10 (API 29), the change stream cannot see that the app is
blocked from the network (Data Saver or background data restriction, app
standby). While the app is blocked, the change stream can report connected
where `connectionStatus()` reports disconnected.

On Android 7 to 8.1 (API 24 to 27), the default network callback follows the
physical network, not a VPN, while `connectionStatus()` reports the VPN. While
a VPN is up, the change stream can report the physical network, for example
`connectionType: "wifi"` and `metered: false`, where `connectionStatus()`
reports `connectionType: "unknown"` and `metered: true`.

## Reference Links

| Item | Link |
| ---- | ---- |
| Tauri Android prerequisites | <https://v2.tauri.app/start/prerequisites/> |
| Tauri mobile plugin development | <https://v2.tauri.app/develop/plugins/develop-mobile/> |
| Android network state guide | <https://developer.android.com/develop/connectivity/network-ops/reading-network-state> |
| Android `PackageManager` API | <https://developer.android.com/reference/android/content/pm/PackageManager> |
| `ConnectivityManager` API | <https://developer.android.com/reference/android/net/ConnectivityManager> |
| `NetworkCapabilities` API | <https://developer.android.com/reference/android/net/NetworkCapabilities> |
| Android 17 behaviour changes | <https://developer.android.com/about/versions/17/behavior-changes-17> |

## Toolchain

| Component | Minimum for this plugin |
| --------- | ----------------------- |
| JDK | 17 |
| Gradle (standalone `android/`) | 9.6.1 (wrapper) |
| AGP | 9.3.1 (standalone `settings.gradle`) |
| Kotlin Gradle Plugin | 2.2.10 default in `android/settings.gradle` (override with `-PkotlinVersion=…`; not matrix-tested in CI) |
| `compileSdk` | 37 |
| Host app Gradle (Tauri 2.12 template) | 8.13+ |

## Scenario Coverage

| Scenario | Status | Expected result |
| -------- | ------ | --------------- |
| Wi-Fi connected | Tested | `connected: true`, `connectionType: "wifi"` |
| Cellular connected | Tested | `connected: true`, `connectionType: "cellular"` |
| Airplane mode | Tested | disconnected |
| Unvalidated cellular network | Tested (API 37 emulator) | `connected: true`, `constrained: false`, `captivePortal: false` |
| Captive portal | Tested (API 37 emulator, fake portal) | `connected: true`, `constrained: false`, `captivePortal: true` |
| Data Saver on metered network | Tested | `metered: true`, `constrained: true` |
| Data Saver on unmetered network | Not tested | `metered: false`, `constrained: false` |
| Metered Wi-Fi | Tested | `metered: true` if Android marks the network metered |
| Temporarily not metered network | Not tested | `metered: false` while capability is present |
| USB-C Ethernet | Not tested | `connectionType: "ethernet"` |
| VPN on Wi-Fi | Not tested | Android 6 to 8.1: `connectionType: "unknown"`, `metered: true` |
| Supported transport classes | Tested by terminal inspection | `ConnectionType[]` without `unknown` |
| Android 17 (API 37) device or emulator | Not tested in CI | Same fields as API 36; re-run Wi-Fi, cellular, Data Saver, metered, and connection status changes |
| Connection status changes | Not tested | one `Status Changes` entry per real change, none for repeats |

## Pre-release checklist (0.2.0)

Before publishing **0.2.0**, run the **Android 17 (API 37)** scenario on a device or
emulator and set the scenario table **Status** to `Tested` when complete. CI compiles
with `compileSdk` 37 but does not execute on-device checks.

## Android 17 / SDK 37 review

Reviewed `Connectivity.kt` against the Android 17 behaviour-change list. No
plugin code changes were required: `connectionStatus()` and
`supportedConnectionTypes()` still use `ConnectivityManager.activeNetwork`,
`getNetworkCapabilities`, and `PackageManager` system features.
`ConnectivityManager.allNetworks` remains available but is deprecated at compile
time with SDK 37; behaviour is unchanged for supplementing supported
transports. `restrictBackgroundStatus` and
`NET_CAPABILITY_TEMPORARILY_NOT_METERED` are unchanged on API 37.

This review did not cover the APIs that the change stream uses in
`ConnectionStatusObserver.kt`: `registerDefaultNetworkCallback`,
`registerNetworkCallback`, `onBlockedStatusChanged`, and
`registerReceiver(..., RECEIVER_NOT_EXPORTED)`. Check them against the Android
17 behaviour changes when running the Android 17 (API 37) scenario.

## Base Test Setup

Use a checkout of this repository with the Android branch selected.

```sh
npm install
npm test
```

Confirm that `adb` can see the test device:

```sh
adb devices
```

The device must appear with the `device` state before running the example app.

```text
List of devices attached
90859562    device
```

## Example App

Initialize Android for the example app if `src-tauri/gen/android` is not already
present:

```sh
cd examples/tauri-app
npm run tauri android init
```

Run the example app on the connected device:

```sh
cd examples/tauri-app
npm run tauri android dev
```

For each scenario, press `Refresh status` in the example app and record the
`Raw response`.

## Useful Observation Commands

Use these commands while changing network state:

```sh
adb devices
adb shell dumpsys connectivity
adb shell pm list features
adb shell cmd netpolicy set restrict-background true
adb shell cmd netpolicy get restrict-background
adb logcat -s RustStdoutStderr Tauri Tauri/Connectivity
```

To toggle Data Saver from the Android UI, open:

```text
Settings > Network & internet > Data Saver
```

The exact Settings path can vary by Android vendor.

For a deterministic Data Saver test, set Android's global restrict-background
policy directly with `adb`:

```sh
adb shell cmd netpolicy set restrict-background true
adb shell cmd netpolicy get restrict-background
```

The expected policy output is:

```text
Restrict background status: enabled
```

Reset the policy after testing:

```sh
adb shell cmd netpolicy set restrict-background false
```

## Supported Connection Types

The `supportedConnectionTypes()` API reports transport classes the device can
use. Android does not expose a complete public SDK inventory of inactive
removable adapters, so the backend combines system features from
`PackageManager` with currently tracked `ConnectivityManager` networks.

### Terminal Feature Check

Run:

```sh
adb shell pm list features | grep -E \
   'android.hardware.wifi|android.hardware.ethernet|android.hardware.telephony'
```

Expected mapping:

| Terminal feature | Expected API item |
| ---------------- | ----------------- |
| `android.hardware.wifi` | `"wifi"` |
| `android.hardware.ethernet` | `"ethernet"` |
| `android.hardware.telephony` | `"cellular"` |

Most phones should include Wi-Fi and telephony:

```json
["wifi", "cellular"]
```

An Android TV or tablet with Ethernet hardware can include Ethernet:

```json
["wifi", "ethernet"]
```

### Terminal Current-Network Check

Inspect Android's currently tracked networks:

```sh
adb shell dumpsys connectivity | grep -E \
   'NetworkAgentInfo|Transports:|Capabilities:'
```

Look for transport labels such as `WIFI`, `ETHERNET`, or `CELLULAR`. These can
add a transport class when Android exposes an attached adapter as a current
network even if that transport is not listed as a system feature.

### End-To-End Example App Check

Run the example app and press the **Refresh** button:

```sh
cd examples/tauri-app
npm run tauri android dev
```

The raw response should contain a deduplicated `supportedConnectionTypes` array
without `"unknown"`, ordered as Wi-Fi, Ethernet, Cellular.

Expected phone example:

```json
{
   "status": {
      "connected": true,
      "metered": false,
      "constrained": false,
      "connectionType": "wifi"
   },
   "supportedConnectionTypes": ["wifi", "cellular"]
}
```

Expected phone with USB-C Ethernet attached and visible to Android:

```json
{
   "status": {
      "connected": true,
      "metered": false,
      "constrained": false,
      "connectionType": "ethernet"
   },
   "supportedConnectionTypes": ["wifi", "ethernet", "cellular"]
}
```

If Android does not expose an inactive removable adapter through system features
or current networks, it will not appear until Android reports it.

## Manual Scenarios

### Wi-Fi Connected

1. Disable mobile data if the device allows it.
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

If Android marks the Wi-Fi network as metered, `metered` can be `true`.

### Unvalidated Network

1. Disconnect Wi-Fi with `adb shell svc wifi disable`.
2. Point Android's connectivity check at an address that does not respond. Run
   `adb shell settings put global <key> http://10.0.2.2:9/generate_204` for
   each of `captive_portal_http_url`, `captive_portal_https_url`,
   `captive_portal_fallback_url` and `captive_portal_other_fallback_urls`.
3. Restart mobile data with `adb shell svc data disable` and
   `adb shell svc data enable`.
4. Confirm that `adb shell dumpsys connectivity` shows the cellular network
   without `VALIDATED`. The status bar shows "!" next to the signal bars.
5. Run or refresh the example app.

Expected response:

```json
{
   "connected": true,
   "metered": true,
   "constrained": false,
   "captivePortal": false,
   "connectionType": "cellular"
}
```

Restore the connectivity check with `adb shell settings delete global <key>`
for each key, then restart mobile data. Then run `adb shell svc wifi enable`.

### Captive Portal

Use the steps for an unvalidated network, but point the HTTP keys at a server
that answers every request with HTTP 302. `10.0.2.2` is the emulator's alias for
the host.

1. On the host, run a server on port 8765 that answers every `GET` with a 302
   redirect.
2. Set `captive_portal_http_url`, `captive_portal_fallback_url` and
   `captive_portal_other_fallback_urls` to `http://10.0.2.2:8765/generate_204`.
   Set `captive_portal_https_url` to `https://10.0.2.2:9/generate_204`.
3. Restart mobile data.
4. Confirm that `adb shell dumpsys connectivity` shows the cellular network with
   `CAPTIVE_PORTAL`.
5. Run or refresh the example app.

Expected response:

```json
{
   "connected": true,
   "metered": true,
   "constrained": false,
   "captivePortal": true,
   "connectionType": "cellular"
}
```

Restore the keys and Wi-Fi as for an unvalidated network.

### Cellular Connected

1. Disconnect Wi-Fi.
2. Enable mobile data.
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

Some carriers or temporary promotions can expose cellular as temporarily
unmetered. In that case, `metered` can be `false`.

### Airplane Mode

1. Enable airplane mode.
2. Make sure Wi-Fi and mobile data are off.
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

### Data Saver On Metered Network

1. Connect to cellular or a metered Wi-Fi network.
2. Enable Data Saver.
3. Run or refresh the example app.

Expected response:

```json
{
   "connected": true,
   "metered": true,
   "constrained": true
}
```

The other fields should continue to reflect the active network.

If Data Saver is enabled while the active network is unmetered, Android should
not restrict that network and the expected response is:

```json
{
   "connected": true,
   "metered": false,
   "constrained": false
}
```

### Connection Status Changes

The example app calls `onConnectionStatusChanged()` when it starts and lists
each status it receives under `Status Changes`, newest first. The status panel
shows each of these statuses as it arrives, and what `Refresh` reads until the
next one arrives; the line under its heading says which of the two it shows. The
first entry is the status at startup. Each later entry must differ from the entry
before it in at least one field.

On Android 7 (API 24) and later, entries follow the default network callbacks
of `ConnectivityManager` and Data Saver changes. On Android 6 (API 23), they
follow the callbacks for networks with internet access, VPNs included, and a
second query one second after each loss. Pressing `Refresh` reads the status
but never adds an entry.

Before Android 10 (API 29), an entry can show `connected: true` while the app is
blocked from the network and `Refresh` reports `connected: false`, as described
at the start of this document.

1. Connect to Wi-Fi with mobile data on, then start the example app.

   Expected: one entry, `connected: true, type: wifi`.

2. Press `Refresh` several times.

   Expected: no new entry.

3. Turn Wi-Fi off.

   Expected: a new entry, `connected: true, type: cellular, metered: true`,
   without pressing `Refresh`. When mobile data stays connected on Wi-Fi
   (Developer options > Mobile data always active, on by default from
   Android 8), no `connected: false` entry comes before it on Android 7
   (API 24) and later. On Android 6 (API 23), one can come first, followed by
   the cellular entry within about a second. When mobile data does not stay
   connected on Wi-Fi, a `connected: false` entry can come first, followed by
   the cellular entry once mobile data reconnects.

4. Turn Wi-Fi back on.

   Expected: a new entry, `type: wifi`, once Android makes Wi-Fi the default
   network.

5. Enable airplane mode, make sure Wi-Fi is off, then disable airplane mode.
   Turn Wi-Fi back on if it stays off.

   Expected: one entry with `connected: false, type: unknown`, then one for each
   network that is restored. On Android 7 (API 24) and later, the
   `connected: false` entry appears about half a second after the last network is
   lost.

6. Stay on Wi-Fi and move away from the access point so the signal strength
   changes.

   Android reports signal strength changes through `onCapabilitiesChanged`, so
   callbacks arrive without a status change. Expected: no new entry.

7. Turn mobile data off, join a Wi-Fi network with a captive portal without
   signing in, then complete the sign-in.

   Expected: an entry with `type: wifi, captivePortal: true`, then one with
   `captivePortal: false` once Android checks the network again after the
   sign-in. `constrained` does not change. Leaving the previous Wi-Fi network
   can add a `connected: false` entry first, and an entry with
   `captivePortal: false` can come before Android detects the portal. With
   mobile data on, Android keeps cellular as the default network while the
   portal blocks Wi-Fi, so no `captivePortal: true` entry appears: expect a
   `type: cellular` entry when the previous Wi-Fi network drops, then a
   `type: wifi` entry after the sign-in.

8. On a metered network, enable Data Saver, then disable it.

   Data Saver changes the background data policy rather than the network, and
   the plugin sends the status again when it changes. Expected on Android 7
   (API 24) and later: one entry with `constrained: true`, then one with
   `constrained: false`. Android 6 (API 23) has no Data Saver, so skip this step
   there. Do not allow the app unrestricted data, with which no entry appears,
   and toggle Data Saver with the `adb` commands of
   [Useful Observation Commands](#useful-observation-commands) so the app stays
   in the foreground: Data Saver also blocks an app in the background, for
   example while it is toggled in Settings, and from Android 10 that adds a
   `connected: false` entry while the app is blocked.

9. Send the app to the background, enable and disable airplane mode, then
   return to the app.

   Expected: the newest entry matches what `Refresh` reports.

10. On Wi-Fi, connect a VPN app, then disconnect it.

    On Android 7 to 8.1 (API 24 to 27), the change stream follows the physical
    network, not the VPN. Expected there: no new entry, while `Refresh` reports
    the VPN with `connectionType: "unknown"` and `metered: true` until the VPN
    disconnects. If the VPN is already up when the app starts, the first entry
    can report the VPN, and an entry with the Wi-Fi status then follows it.
    Otherwise the first entry reports the Wi-Fi status.

    On Android 6 (API 23), expected: an entry that matches what `Refresh`
    reports when the VPN connects, and one with the Wi-Fi status when it
    disconnects. On other versions, expected: the newest entry matches what
    `Refresh` reports.

11. Reload the page: open `chrome://inspect` in Chrome on the computer, choose
    `inspect` under the example app's WebView, and run `location.reload()` in
    the console of the developer tools. Then repeat step 5.

    Expected: `Status Changes` starts again with one entry, the current status,
    and step 5 adds its entries once each, as before the reload.

12. Press `Stop watching`, then enable airplane mode. A few seconds later,
    press `Watch`, then disable airplane mode.

    Expected: enabling airplane mode adds no entry. Pressing `Watch` adds one
    entry with the current status, `connected: false, type: unknown`, and
    disabling airplane mode adds one with the restored network.

`adb` can toggle the radios from a terminal on most Android versions; use the
Settings UI where a command is not available:

```sh
adb shell svc wifi disable
adb shell svc wifi enable
adb shell cmd connectivity airplane-mode enable
adb shell cmd connectivity airplane-mode disable
```

A transition can pass through an intermediate state, for example a captive
portal network before Android detects the portal, or disconnected between Wi-Fi
and cellular on Android 6 (API 23) or when mobile data does not stay connected
on Wi-Fi. Each such state is its own entry. If an entry repeats the one before
it, or a real change produces no entry after a few seconds, record the steps,
the `Status Changes` log, and
`adb logcat -s RustStdoutStderr Tauri Tauri/Connectivity`.
