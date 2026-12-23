# Connectivity Example App

This example Tauri app exercises the local `@silvermine/tauri-plugin-connectivity`
package through a path dependency.

## Run

1. Install dependencies:

   ```sh
   npm install
   ```

2. Start the example:

   ```sh
   npm run dev
   ```

The app shows the current connectivity status while you switch between
offline, Wi-Fi, Ethernet, or metered connections. It reads the status with
`connectionStatus()` at startup and on `Refresh`, and shows each status that
`onConnectionStatusChanged()` reports, with the supported connection types read
again; a line under the heading says which of the two it shows. On macOS and
iOS, a query made before the platform reports its first network path shows that
the status is not known yet rather than an error, until the first status is
reported.

The `Status Changes` list shows each status that `onConnectionStatusChanged()`
reports, newest first with the time it arrived, starting with the status at
startup. It keeps the last 20 entries, is not cleared by `Refresh`, and shows
an error when `onConnectionStatusChanged()` rejects, for example when the
plugin cannot start observing changes. `Refresh`, `Try again`, or `Watch` then
subscribes again. `Stop watching` calls the function that
`onConnectionStatusChanged()` returned, so no entry arrives until `Watch`
subscribes again, which adds an entry with the current status. `Refresh` does
not subscribe again after `Stop watching`. The manual testing documents in
[`docs/`](../../docs/) describe the entries to expect on each platform.
