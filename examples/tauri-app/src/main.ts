import {
   connectionStatus,
   isNotYetKnown,
   supportedConnectionTypes,
   type ConnectionStatus,
   type ConnectionType,
} from '@silvermine/tauri-plugin-connectivity';

import './styles.css';

interface ConnectivitySnapshot {
   status: ConnectionStatus;
   supportedConnectionTypes: ConnectionType[] | null;
   supportedConnectionTypesError?: string;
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

function renderError(error: unknown): void {
   // On macOS and iOS, a query made right after start, before the platform reports its
   // first network path, has no status to return yet.
   const summary = isNotYetKnown(error)
      ? '<p>The connection status is not known yet.</p>'
      : '<p class="error">Failed to query connectivity details.</p>';

   document.querySelector<HTMLDivElement>('#app')!.innerHTML = `
      <main class="page">
         <section class="panel">
            <h1>Tauri Plugin Connectivity</h1>
            ${summary}
            <pre id="error-details"></pre>
            <button id="refresh" type="button">Try again</button>
         </section>
      </main>
   `;

   document.querySelector<HTMLPreElement>('#error-details')!.textContent = String(error);

   bindRefresh();
}

function renderSnapshot(snapshot: ConnectivitySnapshot): void {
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
            <p>Query the plugin and inspect current and supported network transports.</p>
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

   bindRefresh();
}

async function loadConnectivity(): Promise<void> {
   renderLoading();

   try {
      const [ statusResult, supportedTypesResult ] = await Promise.allSettled([
         connectionStatus(),
         supportedConnectionTypes(),
      ]);

      if (statusResult.status === 'rejected') {
         throw statusResult.reason;
      }

      renderSnapshot({
         status: statusResult.value,
         supportedConnectionTypes: supportedTypesResult.status === 'fulfilled'
            ? supportedTypesResult.value
            : null,
         ...supportedTypesResult.status === 'rejected'
            ? { supportedConnectionTypesError: String(supportedTypesResult.reason) }
            : {},
      });
   } catch(error) {
      renderError(error);
   }
}

function bindRefresh(): void {
   document.querySelector<HTMLButtonElement>('#refresh')?.addEventListener('click', () => {
      void loadConnectivity();
   });
}

void loadConnectivity();
