# Tauri Plugin Connectivity

[![CI][ci-badge]][ci-url]

Cross-platform network connectivity detection for Tauri 2.x apps.

This plugin provides a unified API for querying network connection status,
including connection type (WiFi, Ethernet, Cellular), metered/constrained
flags, and reachability. It is designed to help apps make network policy
decisions.

[ci-badge]: https://github.com/silvermine/tauri-plugin-connectivity/actions/workflows/ci.yml/badge.svg
[ci-url]: https://github.com/silvermine/tauri-plugin-connectivity/actions/workflows/ci.yml

## Features

   * Detect connection type (WiFi, Ethernet, Cellular)
   * Query platform-reported transport classes for policy settings
   * Query metered and constrained status for network policy decisions
   * Check internet reachability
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
     the Windows, Linux, and macOS detection backends, public models, and errors.
   * `tauri-plugin-connectivity` (the repository root) is the thin Tauri layer.
     It provides commands, managed state, permissions, and the Android/iOS
     native plugin bridge.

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
         // A later call can succeed.
         return undefined;
      }
      throw error;
   }
}
```

`isNotYetKnown(error)` returns `true` only for the two "not known yet"
rejections, and `false` for any other value, including the other rejections of
this plugin.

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
| `connection_status()` (Rust) | `Error::NotYetKnown` |
| `supported_connection_types()` (Rust) | `Error::SupportedConnectionTypesNotYetKnown` |

None of these waits for the first path. A later query can succeed, and
`isNotYetKnown(error)` returns `true` for both rejections.

Windows, Linux, and Android read the status when they are asked, so they never
return these errors.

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
