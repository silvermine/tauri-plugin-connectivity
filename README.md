# Tauri Plugin Connectivity

[![CI][ci-badge]][ci-url]

Cross-platform network connectivity detection for Tauri 2.x apps.

This plugin provides a unified API for querying network connection status,
including connection type (WiFi, Ethernet, Cellular), metered/constrained
flags, and reachability, and for being notified when that status changes. It
is designed to help apps make network policy decisions.

[ci-badge]: https://github.com/silvermine/tauri-plugin-connectivity/actions/workflows/ci.yml/badge.svg
[ci-url]: https://github.com/silvermine/tauri-plugin-connectivity/actions/workflows/ci.yml

## Features

   * Detect connection type (WiFi, Ethernet, Cellular)
   * Query platform-reported transport classes for policy settings
   * Query metered and constrained status for network policy decisions
   * Check internet reachability
   * Listen for connection status changes from JavaScript or Rust
   * Cross-platform support (Windows, Linux, macOS, iOS, Android)

| Platform | Supported |
| -------- | --------- |
| Windows  | Yes       |
| Linux    | Yes       |
| macOS    | Yes       |
| Android  | Yes       |
| iOS      | Yes       |

## Architecture

The Rust implementation is split into two crates:

   * `connectivity` (`crates/connectivity`) is Tauri-independent and contains
     the Windows, Linux, and macOS detection backends, the platform change
     notifications of `watch_connection_changes`, public models, and errors.
   * `tauri-plugin-connectivity` (the repository root) is the Tauri layer. It
     provides commands, managed state, permissions, the Android/iOS native
     plugin bridge, and the ordered, deduplicated status stream that feeds Rust
     listeners and webview subscriptions.

Desktop Rust code that does not need Tauri can depend on `connectivity`
directly. The Tauri plugin consumes the same crate and re-exports its public
models and error types.

## Getting Started

### Installation

1. Install NPM dependencies:

   ```bash
   npm install
   ```

2. Build the TypeScript bindings:

   ```bash
   npm run build
   ```

3. Build the Rust plugin:

   ```bash
   cargo build
   ```

### Tests

Run all tests (TypeScript and Rust):

```bash
npm test
```

Run TypeScript tests only:

```bash
npm run test:ts
```

Run Rust tests only:

```bash
cargo test --workspace --lib
```

Run the Swift tests for the iOS connectivity mapper (requires macOS and a Swift
toolchain):

```bash
swift test --package-path ios/ConnectivityCore
```

Run the Kotlin tests for the Android connectivity mapper and default network
tracker (requires JDK 17+, Gradle 9.6+ via the repo wrapper, and the Android
SDK):

```bash
cd android && ./gradlew :lib:test
```

To compile the full Android plugin module (AGP 9.3, `compileSdk` 37), populate
`android/.tauri/tauri-api` first by building the crate for Android (see
[Tauri mobile plugin development](https://v2.tauri.app/develop/plugins/develop-mobile/)),
then run `./gradlew assembleDebug` from `android/`. CI runs the same flow with
`-PembeddedHostPluginBuild` to compile the host-embedded plugin layout (see
`.github/workflows/ci.yml`). Host apps on the Tauri 2.12 template need Gradle
9.3.1+ for the Kotlin `compilerOptions` DSL.

Before releasing a version that bumps `compileSdk`, complete the **Android 17
(API 37)** row in
[Android Connectivity Manual Testing](docs/android-connectivity-manual-testing.md)
on a device or emulator (not run in CI).

The Swift and Kotlin tests cover the platform mapping logic and, on Android,
the default network tracking, which live in modules that do not depend on the
Tauri mobile APIs (`ios/ConnectivityCore` and `android/lib`) so the suites can
run without an emulator, a simulator, or a Tauri app build.

### Manual Linux scenario testing

See [Linux Connectivity Manual Testing](docs/linux-connectivity-manual-testing.md)
for WSL2, VirtualBox, NetworkManager, ModemManager, metered, constrained, and
transport-type test scenarios.

### Manual macOS scenario testing

See [macOS Connectivity Manual Testing](docs/macos-connectivity-manual-testing.md)
for current-path transport inventory, disconnected, VPN, metered, and
constrained scenarios.

### Manual Windows scenario testing

See [Windows Connectivity Manual Testing](docs/windows-connectivity-manual-testing.md)
for Wi-Fi, Ethernet, disconnected, metered, and connection status change
scenarios.

The Linux, macOS, Android, and iOS manual testing documents also cover
connection status changes.

## Install

_This plugin requires a Rust version of at least **1.94.0**_

### Rust

Add the plugin to your `Cargo.toml`:

`src-tauri/Cargo.toml`

```toml
[dependencies]
tauri-plugin-connectivity = { git = "https://github.com/silvermine/tauri-plugin-connectivity" }
```

### JavaScript/TypeScript

Install the JavaScript bindings:

```sh
npm install @silvermine/tauri-plugin-connectivity
```

## Usage

### Prerequisites

Initialize the plugin in your `tauri::Builder`:

```rust
fn main() {
   tauri::Builder::default()
      .plugin(tauri_plugin_connectivity::init())
      .run(tauri::generate_context!())
      .expect("error while running tauri application");
}
```

### Permissions

Grant the plugin's default permission set in the capability of each window that
uses it, for example `src-tauri/capabilities/default.json`:

```json
{
   "identifier": "default",
   "windows": ["main"],
   "permissions": [
      "core:default",
      "connectivity:default"
   ]
}
```

`connectivity:default` includes:

| Permission | Allows |
| ---------- | ------ |
| `connectivity:allow-connection-status` | `connectionStatus()` |
| `connectivity:allow-supported-connection-types` | `supportedConnectionTypes()` |
| `connectivity:allow-observe-connection-status` | `onConnectionStatusChanged()` |

`onConnectionStatusChanged()` receives the changes as a Tauri event, so it also
needs `core:event:allow-listen` and `core:event:allow-unlisten`, which are part
of `core:default`. Like any Tauri event, it reaches every webview that may
listen to events, and a webview that may emit events can forge it. See
[the permission reference](permissions/autogenerated/reference.md) for every
permission, including the `deny-*` ones.

Rust code that uses the plugin through `ConnectivityExt` needs no permission.

### API

#### Query connection status

```ts
import { connectionStatus } from '@silvermine/tauri-plugin-connectivity';

async function checkConnection() {
   const status = await connectionStatus();

   console.debug(`Connected: ${status.connected}`);
   console.debug(`Type: ${status.connectionType}`);
   console.debug(`Metered: ${status.metered}`);
   console.debug(`Constrained: ${status.constrained}`);
   console.debug(`Captive portal: ${status.captivePortal}`);
}
```

#### Make network policy decisions

Use the connection status to defer expensive operations unless the connection
is confirmed unrestricted:

```ts
import {
   connectionStatus,
   isNotYetKnown,
   type ConnectionStatus,
} from '@silvermine/tauri-plugin-connectivity';

async function shouldDownload(): Promise<boolean> {
   let status: ConnectionStatus;

   try {
      status = await connectionStatus();
   } catch(error) {
      if (isNotYetKnown(error)) {
         console.debug('Connection status not known yet — deferring download');
         return false;
      }
      throw error;
   }

   if (!status.connected) {
      console.debug('No internet connection');
      return false;
   }

   if (status.captivePortal === true) {
      console.debug('Captive portal detected — deferring download');
      return false;
   }

   if (status.metered !== false || status.constrained !== false) {
      console.debug('Restricted or unknown connection policy — deferring download');
      return false;
   }

   return true;
}
```

On macOS and iOS, a call made right after the app starts can reject because the
status is not known yet. See
[Handle a status that is not known yet](#handle-a-status-that-is-not-known-yet).

#### Query supported transport classes

Use `supportedConnectionTypes()` when the app needs to show policy settings for
transport classes reported by the current platform backend. On Android,
transports declared as `PackageManager` system features are reported even when
inactive; other transports are reported only while currently active:

```ts
import { supportedConnectionTypes } from '@silvermine/tauri-plugin-connectivity';

async function showPolicyOptions() {
   const supportedTypes = await supportedConnectionTypes();

   console.debug(`Supported transports: ${supportedTypes.join(', ')}`);
}
```

#### Handle a status that is not known yet

On macOS and iOS, the status comes from `NWPathMonitor`, which reports the first
network path asynchronously, shortly after the plugin starts it. A
`connectionStatus()` or `supportedConnectionTypes()` call made before then
rejects at once, without waiting, and a later call can succeed. See
[Status Not Known Yet](#status-not-known-yet). Use `isNotYetKnown()` to tell
that rejection from a failure:

```ts
import {
   connectionStatus,
   isNotYetKnown,
   type ConnectionStatus,
} from '@silvermine/tauri-plugin-connectivity';

async function readStatus(): Promise<ConnectionStatus | undefined> {
   try {
      return await connectionStatus();
   } catch(error) {
      if (isNotYetKnown(error)) {
         // onConnectionStatusChanged() reports the status once it is known.
         return undefined;
      }
      throw error;
   }
}
```

`isNotYetKnown(error)` returns `true` only for the two "not known yet"
rejections, and `false` for any other value, including the other rejections of
this plugin.

#### Listen for connection status changes

Use `onConnectionStatusChanged()` to keep connection-dependent UI, such as an
offline banner, in step with the platform:

```ts
import { onConnectionStatusChanged } from '@silvermine/tauri-plugin-connectivity';

const unlisten = await onConnectionStatusChanged((status) => {
   document.body.classList.toggle('offline', !status.connected);
});

// When the UI no longer needs updates:
unlisten();
```

   * When the status is known, the handler is first called with it before the
     promise resolves, so there is no need for a separate `connectionStatus()`
     call that could race the first change. On macOS and iOS, right after the
     app starts, the status may not be known yet: the promise still resolves,
     and the first call comes when the platform reports the first status, which
     can be after the promise resolves.
   * The handler cannot call the returned function from a call made before the
     promise resolves, such as a first call that reports a known status. To stop
     on a given status, note it in the handler and call the function after the
     promise resolves.
   * The plugin sends only a status that differs from the one before in at least
     one field. The supported connection types can change without a call.
   * A burst of platform changes, for example during Wi-Fi roaming or sleep and
     wake, can produce several calls, and changes close together can be merged
     into one call with the newest status. Debounce in the handler if the UI
     should not react to each one.
   * The calls stop when the page reloads, when its window closes, and at once
     when the returned function is called.
   * The promise rejects with the same messages as `connectionStatus()` when the
     platform is unsupported or when the plugin cannot start observing changes,
     and leaves no listener. A later call can succeed. It never rejects because
     the status is not known yet or could not be read.

See [Connection status changes](#connection-status-changes) for what triggers a
change on each platform.

#### Use from Rust

Access the connectivity API from any Tauri manager type via the
extension trait:

```rust
use tauri_plugin_connectivity::ConnectivityExt;

fn check_connection<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
   match app.connectivity().connection_status() {
      Ok(status) => {
         println!("Connected: {}", status.connected);
         println!("Type: {:?}", status.connection_type);
      }
      // macOS and iOS, before the first network path: see "Status Not Known Yet".
      Err(tauri_plugin_connectivity::Error::NotYetKnown) => {
         println!("Connection status not known yet");
      }
      Err(e) => eprintln!("Could not detect connection status: {e}"),
   }
}
```

On macOS and iOS, `connection_status()` returns `Error::NotYetKnown` and
`supported_connection_types()` returns
`Error::SupportedConnectionTypesNotYetKnown` until the platform reports its
first network path. `Error` is `#[non_exhaustive]`, so a `match` on it needs a
catch-all arm.

#### Listen for changes from Rust

Register a handler through the same extension trait, so backend code can react
to changes without going through the webview:

```rust
use tauri_plugin_connectivity::{ConnectionStatusListenerId, ConnectivityExt};

fn watch_connection<R: tauri::Runtime>(
   app: &tauri::AppHandle<R>,
) -> tauri_plugin_connectivity::Result<ConnectionStatusListenerId> {
   app.connectivity().on_connection_status_changed(|status| {
      println!("Connected: {}", status.connected);
   })
}

fn stop_watching<R: tauri::Runtime>(app: &tauri::AppHandle<R>, id: ConnectionStatusListenerId) {
   app.connectivity().remove_connection_status_listener(id);
}
```

   * The handler is first called with the current status as soon as the plugin
     knows it. That call can happen before `on_connection_status_changed`
     returns. On macOS and iOS, right after the app starts, it comes when the
     platform reports the first status.
   * On desktop, the plugin retries a status read that failed 5 seconds later,
     unless a platform notification comes first.
   * Later calls happen only when at least one field differs from the previous
     call. Rust handlers and the frontend receive the statuses in the same
     order, although the frontend can skip a change published while
     `onConnectionStatusChanged()` subscribes.
   * Handlers run on a dedicated plugin delivery thread, one change at a time
     and in order, never on the thread that calls `connection_status()` or
     `on_connection_status_changed()`.
   * Keep handlers short and hand slow work to another thread or task: a slow
     handler delays later changes for every listener and every webview
     subscription.
   * `remove_connection_status_listener` stops the calls and returns `false`
     when the listener is not registered. A change already being delivered can
     still reach the handler once.
   * `on_connection_status_changed` returns `Error::Unsupported` on desktop
     platforms without a backend, and `Error::DetectionFailed` when the platform
     change watcher or the native mobile observer cannot start.
   * The `on_connection_status_changed` call that starts observing can block
     briefly. On desktop, it starts the platform watcher. On mobile, it waits
     for the native bridge to start the native observer. Async code should call
     it from a blocking context, as with `connection_status()`. On Android, the
     native bridge answers on the main (UI) thread, so calling
     `connection_status()`, `supported_connection_types()`, or an
     `on_connection_status_changed()` made before the native observer has
     started, on that thread, for example in an `on_page_load` hook, never
     returns.

#### Use the standalone desktop crate from Rust

Add the Tauri-independent workspace crate directly when connectivity detection
is needed outside the plugin:

```toml
[dependencies]
connectivity = { git = "https://github.com/silvermine/tauri-plugin-connectivity" }
```

```rust
fn check_connection() -> connectivity::Result<bool> {
   let status = match connectivity::connection_status() {
      Ok(status) => status,
      // On macOS, until the path monitor reports its first path.
      Err(connectivity::Error::NotYetKnown) => return Ok(false),
      Err(error) => return Err(error),
   };

   Ok(status.connected
      && status.captive_portal != Some(true)
      && status.metered == Some(false)
      && status.constrained == Some(false))
}
```

The desktop detection calls are synchronous. Async applications should run
them on a blocking worker thread. The Rust-facing `metered` and `constrained`
fields are `Option<bool>`; `None` means the backend could not determine the
value. Restrictive policies should require `Some(false)` rather than treating
an unknown value as safe.

The crate also provides `connectivity::watch_connection_changes`, which calls a
callback when the platform reports that the connection may have changed. On
macOS, a watcher registered before the path monitor's first update is notified
of that update too, so register it before the first read to learn when a status
that was not known yet becomes known. A watcher registered later is first
notified at the next path change. See the
[crate README](crates/connectivity/README.md) for an example.

### Connection Status

The `connectionStatus()` function returns a `ConnectionStatus` object:

| Field            | Type              | Description                                                       |
| ---------------- | ----------------- | ----------------------------------------------------------------- |
| `connected`      | `boolean`         | Whether the device has an active network path                     |
| `metered`        | `boolean \| null` | Whether data usage is billed or limited, or `null` when unknown   |
| `constrained`    | `boolean \| null` | Whether the connection is constrained, or `null` when unknown     |
| `captivePortal`  | `boolean \| null` | Whether the OS detected a captive portal, or `null` when unknown  |
| `connectionType` | `ConnectionType`  | The physical transport: `wifi`, `ethernet`, `cellular`, `unknown` |

For `metered` and `constrained`, `true` means the restriction is confirmed,
`false` means the connection is confirmed unrestricted, and `null` means the
platform could not determine the value. Restrictive policies should require
both fields to be exactly `false`, as shown above, rather than treating an
unknown value as safe.

`constrained` reports data-cost restrictions, and on Linux also NetworkManager
`LIMITED` connectivity. A captive portal is reported in `captivePortal`. Treat
only `true` as a portal, because iOS and macOS report `null` while connected.
`connected: true` does not guarantee internet access, so the result of the
first request is the reliable test.

ModemManager registration states `5`, `7`, and `10` are recognized as roaming
and therefore report `constrained: true` in both Rust and JavaScript. States `7`
and `10` previously reported `false` to JavaScript; this is an intentional
correction.

### Status Not Known Yet

On macOS and iOS, the plugin reads the status from `NWPathMonitor`, which
reports the first network path asynchronously, shortly after the plugin starts
it. The plugin starts it when it initializes, so the first path has normally
arrived before the frontend's first call, but a call made earlier gets no
made-up status. Until the first path arrives:

| API | Result |
| --- | ------ |
| `connectionStatus()` | Rejects with `connection status is not known yet` |
| `supportedConnectionTypes()` | Rejects with `supported connection types are not known yet` |
| `onConnectionStatusChanged()` | Resolves, and calls the handler when the first status arrives |
| `connection_status()` (Rust) | `Error::NotYetKnown` |
| `supported_connection_types()` (Rust) | `Error::SupportedConnectionTypesNotYetKnown` |
| `on_connection_status_changed()` (Rust) | Registers, and calls the handler when the first status arrives |

None of these waits for the first path. A later query can succeed, and
`isNotYetKnown(error)` returns `true` for both rejections. To act on the status
as soon as it is known, subscribe with `onConnectionStatusChanged()` or
`on_connection_status_changed()` rather than retrying a query. Once an
`onConnectionStatusChanged()` handler has received a status, the supported
connection types are known too, so a `supportedConnectionTypes()` call that
rejected can be made again from that first call.

Windows, Linux, and Android read the status when they are asked, so they never
return these errors.

### Connection Status Changes

`onConnectionStatusChanged()` and `on_connection_status_changed` share one
stream of statuses. The plugin starts observing the platform the first time
either is called, and keeps observing for the rest of the app's life, even
after every handler is removed.

How a change reaches the stream depends on the platform:

| Platform | What triggers a change |
| -------- | ---------------------- |
| Windows  | `NetworkInformation.NetworkStatusChanged`, after which the plugin reads the status again |
| Linux    | NetworkManager's broadcast `PropertiesChanged` signals on its root object for `Connectivity`, `ConnectivityCheckEnabled`, `State`, `PrimaryConnection`, and `Metered`, and NetworkManager starting or stopping on the system bus, after which the plugin reads the status again, plus one follow-up check 5 seconds after the plugin subscribes to NetworkManager's signals or the last of these signals since; a check every 5 seconds while the system bus is unavailable, NetworkManager is not running, or NetworkManager did not answer at the last check |
| macOS    | Each path update of the `NWPathMonitor` behind `connectionStatus()` |
| iOS      | Each `NWPathMonitor` path update |
| Android  | `ConnectivityManager` default network callbacks and Data Saver changes from API 24; callbacks for networks with internet access, VPNs included, and a second query one second after each loss on API 23 |

Except on Android (see the platform notes below), the status itself is the
same one `connectionStatus()` returns. Only values that differ from the
previous one in any field are delivered, so a notification that changes nothing
produces no call.

The stream follows these triggers only: `connectionStatus()` from JavaScript
and `connection_status()` from Rust do not feed it.

On desktop, a read after a platform notification that fails is retried every 5
seconds until a read succeeds. Handlers and subscriptions are not told of a
failed read: until then, the last status they received stays current.

Platform notes:

   * On Linux, the plugin reads NetworkManager's cached `Connectivity` property.
     A captive portal or limited connection is reported when NetworkManager's
     own connectivity check updates that property.
   * On Linux, the follow-up check 5 seconds after the plugin subscribes to
     NetworkManager's signals, the last NetworkManager status signal, or
     NetworkManager starting or stopping, corrects a read that fell back to the
     passive path while NetworkManager was busy, and picks up the result of
     NetworkManager's connectivity check once it settles. Changes of other
     NetworkManager properties do not postpone it.
   * On Linux, NetworkManager signals that arrive while a read runs are merged
     into one more read. A `PropertiesChanged` signal sent to the app directly
     rather than broadcast is ignored, because any local process could send
     one.
   * On Linux, ModemManager is not watched, so a change in cellular roaming,
     which affects `constrained`, appears with the next NetworkManager change.
   * On macOS and iOS, a handler registered before the path monitor's first
     update is first called with the status of that update. See
     [Status Not Known Yet](#status-not-known-yet).
   * On macOS and iOS, a path that is not satisfied always reports the same
     disconnected status (see [Platform mapping](#platform-mapping)), so a flag
     that changes while the path stays unsatisfied produces no change.
   * On Android 7 (API 24) and later, the plugin derives the status from the
     arguments of the default network callbacks. From Android 10 (API 29),
     `onBlockedStatusChanged` makes it report disconnected while the app is
     blocked from the network. Toggling Data Saver sends the status again, so on
     a metered network, enabling and then disabling Data Saver produces one
     change with `constrained: true` and then one with `constrained: false`.
     This holds for an app in the foreground that is not allowed unrestricted
     data. With unrestricted data, Data Saver changes nothing. Otherwise, Data
     Saver also blocks the app while it is in the background, for example while
     Data Saver is toggled in Settings, and from Android 10 the stream reports
     disconnected until the app returns to the foreground or Data Saver is
     turned off.
   * On Android 7 (API 24) and later, Android reports the loss of the default
     network before the network that replaces it, so the plugin sends the
     status 500 ms after the latest loss. A Wi-Fi-to-cellular handover then
     reports no disconnected status in between when mobile data stays
     connected on Wi-Fi (Developer options > Mobile data always active, on by
     default from Android 8). Otherwise, a disconnected status can come first.
     A real loss is reported 500 ms late, and a Data Saver change during those
     500 ms is reported with it.
   * Before Android 10 (API 29), the change stream cannot see that the app is
     blocked from the network (Data Saver or background data restriction, app
     standby). While the app is blocked, it can report connected where
     `connectionStatus()` reports disconnected.
   * On Android 7 to 8.1 (API 24 to 27), the default network callbacks follow
     the physical network, not a VPN. While a VPN is up, the change stream
     reports the physical network where `connectionStatus()` reports the VPN,
     with `connectionType: "unknown"` and `metered: true`. If a VPN is up when
     observing starts, the first status can report the VPN and be followed by
     the physical network's, or the physical network's can be the only one.
   * On Android 6 (API 23), each callback for a network with internet access,
     VPNs included, sends the status that a `connectionStatus()` query returns
     at that time. A loss also sends a second query one second later, because
     Android 6 picks the next default network only after it reports the loss,
     and sends no callback when a network it already reported becomes the
     default. A callback while the app is in the background on a metered
     network, with background data restricted or Battery Saver on, sends
     disconnected, and the change stream keeps that status after the app
     returns to the foreground, until the next callback.

### Supported Connection Types

The `supportedConnectionTypes()` function returns `ConnectionType[]`. The array
is deduplicated and excludes `unknown`. Its availability semantics are
platform-specific, as described below. An empty array means detection succeeded
but found no supported transports. Detection failures reject the promise when
no supported transport can be recovered; when at least one transport is
recovered, the array can be a best-effort partial inventory if another
interface cannot be inspected.

| Platform | Mapping |
| -------- | ------- |
| Windows  | Present hardware-backed adapters from Win32 `GetAdaptersAddresses()` and `GetIfEntry2()` mapped by IANA interface type |
| Linux    | NetworkManager realized `Devices` mapped by `DeviceType`; sysfs fallback when NetworkManager is unavailable |
| macOS    | Interfaces of the current satisfied `NWPath` mapped by `nw_interface_get_type()` |
| iOS      | Interfaces of the current satisfied `NWPath.availableInterfaces` mapped by `NWInterface.InterfaceType` |
| Android  | `PackageManager` hardware features plus current `ConnectivityManager` networks |

Android does not expose a complete public SDK inventory of inactive removable
network adapters. Transports that are not declared as `PackageManager` system
features are reported only while Android exposes them as currently active
through `ConnectivityManager`.

On macOS and iOS, the array reflects the interfaces of the current network
path reported by `NWPathMonitor`, so inactive transports are not listed. Before
the monitor reports its first path, the promise rejects with
`supported connection types are not known yet`. See
[Status Not Known Yet](#status-not-known-yet).

#### Platform mapping

| Field            | Windows                                                                             | Linux                                             | macOS                                          | iOS                         | Android                            |
| ---------------- | ----------------------------------------------------------------------------------- | ------------------------------------------------- | ---------------------------------------------- | --------------------------- | ---------------------------------- |
| `connected`      | `InternetAccess` or `ConstrainedInternetAccess`                                     | NetworkManager `FULL`/`PORTAL`/`LIMITED` or up IPv4/IPv6 default route fallback | `nw_path_get_status == satisfied`              | `NWPath.status` satisfied   | `NET_CAPABILITY_INTERNET`          |
| `metered`        | `NetworkCostType` Fixed/Variable; Unknown is `None` in Rust and `null` in JavaScript | NetworkManager primary device `Metered`; unknown/unavailable signals are `None` in Rust and `null` in JavaScript | `nw_path_is_expensive`                         | `NWPath.isExpensive`        | absence of `NOT_METERED`           |
| `constrained`    | Data-limit, roaming, or background data restrictions; computed independently of `metered`, so unknown cost alone does not make this `None` | NetworkManager limited/metered or cellular roaming; unknown/unavailable signals are `None` in Rust and `null` in JavaScript | `nw_path_is_constrained`                       | `NWPath.isConstrained`      | `RESTRICT_BACKGROUND_STATUS_ENABLED` (Data Saver, or the app's background data turned off) on a metered active network |
| `captivePortal`  | `ConstrainedInternetAccess`                                                         | NetworkManager `PORTAL`; `UNKNOWN`, a disabled connectivity check, and the passive fallback are `None` in Rust and `null` in JavaScript | `None`/`null` while connected (no public signal) | `null` while connected (no public signal) | `NET_CAPABILITY_CAPTIVE_PORTAL`    |
| `connectionType` | WWAN/WLAN/IANA interface type                                                       | NetworkManager device type or sysfs fallback      | First `nw_path_enumerate_interfaces` entry     | `NWPath.usesInterfaceType(_:)` priority | `TRANSPORT_*` capabilities         |

On macOS and iOS, a path that is not satisfied reports `connected: false`,
`metered: false`, `constrained: false`, `captivePortal: false`, and
`connectionType: "unknown"`, whatever flags the path carries.

## Development Standards

This project follows the
[Silvermine standardization](https://github.com/silvermine/standardization)
guidelines. Key standards include:

   * **EditorConfig**: Consistent editor settings across the team
   * **Markdownlint**: Markdown linting for documentation
   * **Commitlint**: Conventional commit message format
   * **Code Style**: 3-space indentation, LF line endings

### Running Standards Checks

```bash
npm run standards
```

Rust dependencies are checked with cargo-deny on every push and pull request. The example
app has its own lockfile and is not checked. Run the same check locally:

```bash
cargo install cargo-deny@0.20.2 --locked
cargo deny --workspace --all-features --locked check
```

Fix advisories by updating the dependency where possible. Any exception in `deny.toml`
must say why an update cannot resolve it.

## License

MIT

## Contributing

Contributions are welcome! Please follow the established coding standards
and commit message conventions.
