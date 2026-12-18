# Connectivity

Tauri-independent network connectivity detection for desktop Rust applications.

The crate provides synchronous APIs for Windows, Linux, and macOS:

   * `connection_status()` returns reachability, metered/constrained flags, the
     captive portal flag, and the primary connection type.
   * `supported_connection_types()` returns the transport classes reported by
     the current platform backend.
   * `watch_connection_changes(on_change)` calls `on_change` whenever the
     platform reports that the connection may have changed.

## Installation

```toml
[dependencies]
connectivity = { git = "https://github.com/silvermine/tauri-plugin-connectivity" }
```

## Usage

```rust,no_run
fn main() -> connectivity::Result<()> {
   match connectivity::connection_status() {
      Ok(status) => {
         if status.connected
            && status.metered == Some(false)
            && status.constrained == Some(false)
            && status.captive_portal != Some(true)
         {
            println!("network is suitable for unrestricted work");
         }
      }
      // On macOS, until the path monitor reports its first path.
      Err(connectivity::Error::NotYetKnown) => println!("connection status not known yet"),
      Err(error) => return Err(error),
   }

   match connectivity::supported_connection_types() {
      Ok(supported_types) => println!("supported transports: {supported_types:?}"),
      Err(connectivity::Error::SupportedConnectionTypesNotYetKnown) => {
         println!("supported transports not known yet");
      }
      Err(error) => return Err(error),
   }

   Ok(())
}
```

Both detection functions are synchronous because they call platform APIs
directly. Applications using an async runtime should run them on a blocking
worker thread.

The `metered`, `constrained` and `captive_portal` fields are `Option<bool>`.
`None` means the backend cannot determine the value; in particular, Linux's
passive fallback does not have cost or constraint information. Callers enforcing
a restrictive network policy should require `Some(false)` for `metered` and
`constrained`, as shown above. `captive_portal` can be `None` while connected
on macOS and Linux, so check only for `Some(true)`.

Android and iOS detection remain part of the Tauri plugin's native mobile
bridge and are not implemented by this crate.

## Status Not Known Yet

On macOS, `connection_status()` and `supported_connection_types()` answer from
the latest update of an `NWPathMonitor`. The first call to either of them or to
`watch_connection_changes` starts the monitor, which reports the first path
asynchronously, shortly after. Until then, they return `Error::NotYetKnown` and
`Error::SupportedConnectionTypesNotYetKnown` rather than a made-up status,
without waiting, and a later call can succeed.

To learn when the status becomes known, register with
`watch_connection_changes` before the first read, as in the example below: the
first update notifies too, after it is stored. Windows and Linux query the
platform on each call and never return these errors.

`Error` is `#[non_exhaustive]`, so a `match` on it needs a catch-all arm.

## Watching For Changes

`watch_connection_changes` registers a callback with the platform and returns a
`ConnectionWatcher`. Notifications continue until the watcher is dropped.

The callback carries no status, and a notification does not guarantee that the
status changed: the callback can be called when nothing changed, and several
platform changes can arrive as one call. Read the status with
`connection_status()` and compare it with the last one you read.

On every backend, the callback runs outside any lock, so it can call
`connection_status()`. On macOS, it runs on the path monitor's dispatch queue,
and on Windows on a system thread pool thread. On Linux, it runs on a dedicated
thread rather than one of the D-Bus runtime, and the notifications that arrive
before a call starts, for example while the previous call runs, are merged into
that call, which still comes after the last of them. Keep the callback short
all the same, and hand slow work to another thread. On macOS, a slow callback
also holds back the next path update, so `connection_status()` answers the
older status until it returns. On Windows, calls are not serialized and can
overlap. The example below forwards each notification to the main thread,
which reads and compares the status:

```rust,no_run
use std::sync::mpsc;

use connectivity::{ConnectionStatus, Error};

fn main() -> connectivity::Result<()> {
   let (notify, notifications) = mpsc::channel();

   // Start watching before the first read, so no change is missed in between.
   let _watcher = connectivity::watch_connection_changes(move || {
      let _ = notify.send(());
   })?;
   let mut last = read_status()?;

   if let Some(status) = &last {
      println!("connection status: {status:?}");
   }

   for () in notifications {
      let Some(status) = read_status()? else {
         continue;
      };

      if last.as_ref() != Some(&status) {
         println!("connection status: {status:?}");
         last = Some(status);
      }
   }

   Ok(())
}

/// Returns `None` until the platform reports the status. On macOS, the
/// watcher is notified once it does.
fn read_status() -> connectivity::Result<Option<ConnectionStatus>> {
   match connectivity::connection_status() {
      Ok(status) => Ok(Some(status)),
      Err(Error::NotYetKnown) => Ok(None),
      Err(error) => Err(error),
   }
}
```

The notification sources are:

| Platform | Source |
| -------- | ------ |
| Windows  | `NetworkInformation.NetworkStatusChanged` |
| Linux    | NetworkManager's broadcast `PropertiesChanged` signals on its root object for `Connectivity`, `ConnectivityCheckEnabled`, `State`, `PrimaryConnection`, and `Metered`, and NetworkManager starting or stopping on the system bus, plus one follow-up notification 5 seconds after the watcher subscribes or the last of these signals since; a notification every 5 seconds while the system bus is unavailable, NetworkManager is not running, or NetworkManager did not answer at the last check |
| macOS    | Each update of the `NWPathMonitor` behind `connection_status()`, including the first, delivered after the update is stored, so a read from the callback returns it |

On Linux, the follow-up notification prompts one more read once
NetworkManager settles: it corrects a read that fell back to the passive path
while NetworkManager was busy, and picks up the result of NetworkManager's
connectivity check. Changes of other NetworkManager properties do not delay
it. A `PropertiesChanged` signal sent to the application directly rather than
broadcast is ignored, because any local process could send one. ModemManager
is not watched, so a change in cellular roaming, which affects `constrained`,
raises no notification of its own and shows in the next `connection_status()`
read.

`watch_connection_changes` returns `Error::Unsupported` on targets without a
backend, and `Error::DetectionFailed` when the platform refuses the
registration.

Dropping the watcher stops the notifications. On every backend, a notification
already in progress can still call the callback once after the watcher is
dropped, so the callback must tolerate running after its owner stopped
watching, as the example does by ignoring a failed `send`.

## Tests

Run `cargo test -p connectivity --lib`. On Linux, the D-Bus regression tests
require `dbus-daemon` and start private buses with mock NetworkManager and
ModemManager services. They do not use or modify the system bus.

## License

MIT
