import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type { UnlistenFn } from '@tauri-apps/api/event';

const CONNECTION_STATUS_CHANGED_EVENT = 'connectivity://connection-status-changed';

// The `Display` texts of `Error::NotYetKnown` and
// `Error::SupportedConnectionTypesNotYetKnown` in the `connectivity` crate. A Rust
// test checks that they match.
const NOT_YET_KNOWN_MESSAGES: readonly string[] = [
   'connection status is not known yet',
   'supported connection types are not known yet',
];

/**
 * Describes the physical or logical transport used to connect to the network.
 *
 * When multiple interfaces are active simultaneously (e.g. WiFi + Cellular),
 * this represents the preferred/primary transport as determined by the OS.
 */
export type ConnectionType = 'wifi' | 'ethernet' | 'cellular' | 'unknown';

/**
 * Information about the current network connection.
 *
 * Combines reachability, cost/constraint flags, and the physical connection type
 * to give callers enough context to make network policy decisions.
 */
export interface ConnectionStatus {

   /**
    * Whether the device has an active network path.
    *
    * A connected path can have no internet access, for example behind a captive
    * portal. `captivePortal` shows a portal that the OS found, on the platforms
    * that report one. No field confirms internet access, so use the result of
    * the first request.
    */
   connected: boolean;

   /**
    * Whether data usage is billed or limited (e.g. mobile data plans, capped
    * hotspots), or `null` when the platform cannot determine the cost.
    *
    * Platform mapping:
    * - **Windows:** `NetworkCostType` is `Fixed` or `Variable`; `Unknown`
    *   returns `null`
    * - **Linux:** NetworkManager primary device `Metered` is `YES` or
    *   `GUESS_YES`; unknown values and the passive fallback return `null`
    * - **iOS:** `NWPath.isExpensive`
    * - **Android:** absence of `NET_CAPABILITY_NOT_METERED`
    */
   metered: boolean | null;

   /**
    * Whether the connection is constrained — approaching or over its data limit,
    * roaming, or background data usage is restricted, or `null` when the
    * platform cannot determine the constraint state.
    *
    * Platform mapping:
    * - **Windows:** `ApproachingDataLimit`, `OverDataLimit`, `Roaming`, or
    *   `BackgroundDataUsageRestricted`
    * - **Linux:** NetworkManager `Connectivity` is `LIMITED`,
    *   primary device is metered, or ModemManager reports cellular roaming;
    *   unknown values and the passive fallback can return `null`
    * - **iOS:** `NWPath.isConstrained` (Low Data Mode)
    * - **Android:** `RESTRICT_BACKGROUND_STATUS_ENABLED` (Data Saver, or the
    *   app's background data turned off) on a metered active network
    */
   constrained: boolean | null;

   /**
    * Whether the OS found a captive portal on the active network, or `null`
    * when the platform does not report portals or cannot tell. A disconnected
    * status reports `false` on every platform.
    *
    * The value comes from the OS check of the active network only. It does not
    * show a portal on another network, for example Wi-Fi while cellular is the
    * default. A proxy that changes plain HTTP can make the OS report a portal on
    * a network that works.
    *
    * Platform mapping:
    * - **Windows:** `NetworkConnectivityLevel` is `ConstrainedInternetAccess`
    * - **Linux:** NetworkManager `Connectivity` is `PORTAL`; `FULL` and
    *   `LIMITED` return `false` when `ConnectivityCheckEnabled` is true;
    *   otherwise, and for `UNKNOWN` and the passive fallback, `null`
    * - **Android:** `NET_CAPABILITY_CAPTIVE_PORTAL`
    * - **iOS and macOS:** `null` while connected (no public signal)
    */
   captivePortal: boolean | null;

   /**
    * The physical or logical transport used to connect to the network. When
    * `connected` is `false`, this will be `'unknown'`.
    */
   connectionType: ConnectionType;
}

/**
 * Returns the current network connection status.
 *
 * @returns A promise that resolves with the current {@link ConnectionStatus}.
 * @throws Rejects with a string error when the platform is unsupported, when the
 * status is not known yet, or when native status detection fails. Unsupported
 * platforms use the message
 * `connection status detection is not supported on this platform`. On macOS and
 * iOS, a call made before the platform reports its first network path uses
 * `connection status is not known yet` (see {@link isNotYetKnown}). Backend
 * failures use `connection status detection failed: ...` or
 * `connection status detection failed with native error code <code>: ...`.
 */
export async function connectionStatus(): Promise<ConnectionStatus> {
   return invoke<ConnectionStatus>('plugin:connectivity|connection_status');
}

/**
 * Returns the connection transport classes reported by the platform backend.
 *
 * The result is deduplicated and excludes `'unknown'`. On Apple platforms it
 * contains interfaces available to the current satisfied path, so inactive
 * transports are not listed. Other platforms can report present hardware or
 * currently visible networks.
 * An empty array means detection succeeded but found no supported transports;
 * the promise rejects when detection fails before any supported transport can
 * be recovered. When at least one transport is recovered, the result can be a
 * best-effort partial inventory if another interface cannot be inspected.
 * On Android, transports not declared as `PackageManager` system features are
 * reported only while currently active.
 *
 * On macOS and iOS, once a handler of {@link onConnectionStatusChanged} has received a
 * status, the supported transports are known too, so a call that rejected because they
 * were not known yet can be made again from that first handler call.
 *
 * @throws Rejects with a string error when the platform is unsupported, when the
 * transports are not known yet, or when native transport detection fails.
 * Unsupported platforms use the message
 * `supported connection type detection is not supported on this platform`. On
 * macOS and iOS, a call made before the platform reports its first network path
 * uses `supported connection types are not known yet` (see {@link isNotYetKnown}).
 * Backend failures use `supported connection type detection failed: ...` or
 * `supported connection type detection failed with native error code <code>: ...`.
 */
export async function supportedConnectionTypes(): Promise<Exclude<ConnectionType, 'unknown'>[]> {
   return invoke<Exclude<ConnectionType, 'unknown'>[]>(
      'plugin:connectivity|supported_connection_types'
   );
}

/**
 * Returns whether `error`, a rejection of {@link connectionStatus} or
 * {@link supportedConnectionTypes}, means that the platform has not reported a network
 * path yet. A later call can succeed. Only macOS and iOS reject this way, right after
 * the app starts; {@link onConnectionStatusChanged} reports the status once it is known.
 *
 * @param error - the rejection reason to check
 * @returns `true` when `error` is one of the "not known yet" messages
 */
export function isNotYetKnown(error: unknown): boolean {
   return typeof error === 'string' && NOT_YET_KNOWN_MESSAGES.includes(error);
}

/**
 * A connection status and its position in the plugin's stream of changes. A higher
 * `sequence` means a newer status.
 */
interface ConnectionStatusSnapshot {
   sequence: number;
   status: ConnectionStatus;
}

/**
 * Calls `handler` with the current network connection status, and then each time the
 * status changes, until the returned function is called.
 *
 * When the status is known, the first call reports it before the returned promise
 * resolves, so there is no need for a separate {@link connectionStatus} call that could
 * race the first change. On macOS and iOS, right after the app starts, the platform may
 * not have reported a status yet: the first call then comes when the first status
 * arrives, which can be after the promise resolves. A call made before the promise
 * resolves, such as a first call that reports a known status, cannot use the returned
 * function yet. The plugin reports only a status that differs from the one before in at
 * least one field. Several changes in quick succession can be reported as one call with
 * the newest status.
 *
 * The changes arrive as a Tauri event, so the webview needs `core:event:allow-listen` and
 * `core:event:allow-unlisten`, both part of `core:default`, as well as
 * `connectivity:allow-observe-connection-status`, part of `connectivity:default`. The
 * calls stop when the page reloads.
 *
 * @param handler - called with each new {@link ConnectionStatus}
 * @returns A promise that resolves with a function that stops the calls.
 * @throws Rejects with the same string errors as {@link connectionStatus}, and leaves no
 * listener, when the platform is unsupported or when the plugin cannot start observing
 * connection changes. A later call can succeed. It does not reject because the status is
 * not known yet or could not be read: the first call then comes when a status is known.
 * An error that `handler` throws in a call made before the promise resolves can also
 * reject it.
 */
export async function onConnectionStatusChanged(
   handler: (status: ConnectionStatus) => void
): Promise<UnlistenFn> {
   let lastSequence = 0;

   // The answer and the events can arrive in either order. Applying only a newer sequence
   // keeps the newest status whichever arrives first.
   const apply = (snapshot: ConnectionStatusSnapshot): void => {
      if (snapshot.sequence > lastSequence) {
         lastSequence = snapshot.sequence;
         handler(snapshot.status);
      }
   };

   // Listen before starting the observer, so no change published in between is lost.
   const unlisten = await listen<ConnectionStatusSnapshot>(CONNECTION_STATUS_CHANGED_EVENT, (event) => {
      apply(event.payload);
   });

   try {
      // `null` means the status is not known yet, and the first event will carry it.
      const snapshot = await invoke<ConnectionStatusSnapshot | null>('plugin:connectivity|observe_connection_status');

      if (snapshot) {
         apply(snapshot);
      }
   } catch(error) {
      unlisten();
      throw error;
   }

   return unlisten;
}
