import {
   connectionStatus,
   isNotYetKnown,
   onConnectionStatusChanged,
   supportedConnectionTypes,
   type ConnectionStatus,
   type ConnectionType,
} from '@silvermine/tauri-plugin-connectivity';

import './styles.css';

interface SupportedTypes {
   supportedConnectionTypes: ConnectionType[] | null;
   supportedConnectionTypesError?: string;
}

interface ConnectivitySnapshot extends SupportedTypes {
   status: ConnectionStatus;
}

const MAX_STATUS_CHANGES = 20;

// Kept outside the rendered markup, so the log survives each re-render.
const statusChanges: string[] = [];

let renderCount = 0,
    isWatching = false,
    statusChangesError: string | undefined,
    stopWatching: (() => void) | undefined;

function describeStatus(status: ConnectionStatus): string {
   return `connected: ${status.connected}, type: ${status.connectionType}, `
      + `metered: ${status.metered}, constrained: ${status.constrained}, `
      + `captivePortal: ${status.captivePortal}`;
}

function statusChangesSection(): string {
   return `
      <section class="changes-section" aria-labelledby="changes-heading">
         <h2 id="changes-heading">Status Changes</h2>
         <p id="status-changes-error" class="error" hidden></p>
         <button id="toggle-watching" type="button"></button>
         <ol id="status-changes" class="change-log"></ol>
      </section>
   `;
}

function renderStatusChanges(): void {
   const list = document.querySelector<HTMLOListElement>('#status-changes'),
         error = document.querySelector<HTMLParagraphElement>('#status-changes-error'),
         toggle = document.querySelector<HTMLButtonElement>('#toggle-watching');

   if (!list || !error || !toggle) {
      return;
   }

   list.replaceChildren(...statusChanges.map((change) => {
      const item = document.createElement('li');

      item.textContent = change;
      return item;
   }));

   error.hidden = statusChangesError === undefined;
   error.textContent = statusChangesError ?? '';
   toggle.textContent = isWatching ? 'Stop watching' : 'Watch';
}

/**
 * Starts a render of the panel and returns a check that tells whether it is still the
 * newest one. Queries and status changes both render the panel and can finish out of
 * order, so a render is shown only when no later one has started.
 *
 * @returns a check that tells whether no render started after this one
 */
function startRender(): () => boolean {
   const render = renderCount + 1;

   renderCount = render;

   return () => {
      return render === renderCount;
   };
}

async function readSupportedTypes(): Promise<SupportedTypes> {
   try {
      return { supportedConnectionTypes: await supportedConnectionTypes() };
   } catch(error) {
      return { supportedConnectionTypes: null, supportedConnectionTypesError: String(error) };
   }
}

/**
 * Shows a reported status in the panel, with the supported types read again because they
 * can change with it.
 *
 * @param status - the status `onConnectionStatusChanged()` reported
 * @param time - when it arrived, as shown in its `Status Changes` entry
 */
async function showStatusChange(status: ConnectionStatus, time: string): Promise<void> {
   const isNewest = startRender(),
         supportedTypes = await readSupportedTypes();

   if (isNewest()) {
      renderSnapshot({ status, ...supportedTypes }, `Reported by onConnectionStatusChanged() at ${time}.`);
   }
}

async function watchStatusChanges(): Promise<void> {
   // Set at once, so that neither Refresh nor `Watch` subscribes again while this call
   // runs.
   isWatching = true;
   statusChangesError = undefined;
   renderStatusChanges();

   try {
      stopWatching = await onConnectionStatusChanged((status) => {
         const time = new Date().toLocaleTimeString();

         statusChanges.unshift(`${time} ${describeStatus(status)}`);
         statusChanges.splice(MAX_STATUS_CHANGES);
         renderStatusChanges();
         void showStatusChange(status, time);
      });
   } catch(error) {
      isWatching = false;
      statusChangesError = `Failed to watch status changes: ${String(error)}`;
      renderStatusChanges();
   }
}

/**
 * Stops the running subscription, or subscribes again when none runs. Does nothing
 * while a subscription starts.
 */
function toggleWatching(): void {
   if (stopWatching) {
      stopWatching();
      stopWatching = undefined;
      isWatching = false;
      renderStatusChanges();
   } else if (!isWatching) {
      void watchStatusChanges();
   }
}

function renderLoading(): void {
   document.querySelector<HTMLDivElement>('#app')!.innerHTML = `
      <main class="page">
         <section class="panel">
            <h1>Tauri Plugin Connectivity</h1>
            <p>Loading connectivity details...</p>
         </section>
      </main>
   `;
}

function renderError(error: unknown, source: string): void {
   // On macOS and iOS, a query made right after start, before the platform reports its
   // first network path, has no status to return yet. The panel shows the status once
   // onConnectionStatusChanged() reports it.
   const summary = isNotYetKnown(error)
      ? '<p>The connection status is not known yet.</p>'
      : '<p class="error">Failed to query connectivity details.</p>';

   document.querySelector<HTMLDivElement>('#app')!.innerHTML = `
      <main class="page">
         <section class="panel">
            <h1>Tauri Plugin Connectivity</h1>
            ${summary}
            <p class="source">${source}</p>
            <pre id="error-details"></pre>
            <button id="refresh" type="button">Try again</button>
            ${statusChangesSection()}
         </section>
      </main>
   `;

   document.querySelector<HTMLPreElement>('#error-details')!.textContent = String(error);

   renderStatusChanges();
   bindButtons();
}

function renderSnapshot(snapshot: ConnectivitySnapshot, source: string): void {
   const supportedTypes = snapshot.supportedConnectionTypes === null
      ? '<li class="muted">unavailable</li>'
      : snapshot.supportedConnectionTypes
         .map((connectionType) => {
            return `<li>${connectionType}</li>`;
         })
         .join('') || '<li class="muted">none reported</li>';
   // On macOS and iOS, the first network path can arrive between the two queries, so the
   // supported types can be not known yet while the status is.
   const supportedTypesErrorClass = isNotYetKnown(snapshot.supportedConnectionTypesError)
      ? ''
      : ' class="error"';
   const supportedTypesError = snapshot.supportedConnectionTypesError
      ? `<p id="supported-types-error"${supportedTypesErrorClass}></p>`
      : '';

   document.querySelector<HTMLDivElement>('#app')!.innerHTML = `
      <main class="page">
         <section class="panel">
            <h1>Tauri Plugin Connectivity</h1>
            <p class="source">${source}</p>
            <dl class="status-grid">
               <div>
                  <dt>Connected</dt>
                  <dd>${snapshot.status.connected}</dd>
               </div>
               <div>
                  <dt>Connection Type</dt>
                  <dd>${snapshot.status.connectionType}</dd>
               </div>
               <div>
                  <dt>Metered</dt>
                  <dd>${snapshot.status.metered}</dd>
               </div>
               <div>
                  <dt>Constrained</dt>
                  <dd>${snapshot.status.constrained}</dd>
               </div>
               <div>
                  <dt>Captive Portal</dt>
                  <dd>${snapshot.status.captivePortal}</dd>
               </div>
            </dl>
            <section class="supported-section" aria-labelledby="supported-heading">
               <h2 id="supported-heading">Supported Connection Types</h2>
               <ul class="supported-list">
                  ${supportedTypes}
               </ul>
               ${supportedTypesError}
            </section>
            <button id="refresh" type="button">Refresh</button>
            ${statusChangesSection()}
            <h2>Raw response</h2>
            <pre id="raw-response"></pre>
         </section>
      </main>
   `;

   document.querySelector<HTMLPreElement>('#raw-response')!.textContent =
      JSON.stringify(snapshot, null, 3);

   if (snapshot.supportedConnectionTypesError) {
      document.querySelector<HTMLParagraphElement>('#supported-types-error')!.textContent =
         snapshot.supportedConnectionTypesError;
   }

   renderStatusChanges();
   bindButtons();
}

async function loadConnectivity(): Promise<void> {
   const isNewest = startRender(),
         statusRead = connectionStatus(),
         supportedTypesRead = readSupportedTypes();

   renderLoading();

   try {
      const status = await statusRead,
            supportedTypes = await supportedTypesRead;

      if (isNewest()) {
         renderSnapshot(
            { status, ...supportedTypes },
            `Read with connectionStatus() at ${new Date().toLocaleTimeString()}.`
         );
      }
   } catch(error) {
      if (isNewest()) {
         renderError(error, `Read with connectionStatus() at ${new Date().toLocaleTimeString()}.`);
      }
   }
}

function bindButtons(): void {
   document.querySelector<HTMLButtonElement>('#refresh')?.addEventListener('click', () => {
      void loadConnectivity();

      // A rejected subscription can succeed on a later call. One stopped with
      // `Stop watching` waits for `Watch`.
      if (statusChangesError !== undefined) {
         void watchStatusChanges();
      }
   });

   document.querySelector<HTMLButtonElement>('#toggle-watching')
      ?.addEventListener('click', toggleWatching);
}

void loadConnectivity();
void watchStatusChanges();
