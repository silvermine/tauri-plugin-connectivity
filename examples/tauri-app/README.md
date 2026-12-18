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

The app shows the current connectivity status and lets you refresh it while
switching between offline, Wi-Fi, Ethernet, or metered connections. On macOS
and iOS, a query made before the platform reports its first network path shows
that the status is not known yet rather than an error.
