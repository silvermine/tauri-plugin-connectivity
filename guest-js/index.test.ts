import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { mockIPC, clearMocks } from '@tauri-apps/api/mocks';
import {
   connectionStatus,
   ConnectionStatus,
   isNotYetKnown,
   onConnectionStatusChanged,
   supportedConnectionTypes,
} from './index';

let lastCmd = '';

const CONNECTED_WIFI: ConnectionStatus = {
   connected: true,
   metered: false,
   constrained: false,
   captivePortal: false,
   connectionType: 'wifi',
};

const CONNECTED_CELLULAR: ConnectionStatus = {
   connected: true,
   metered: true,
   constrained: false,
   captivePortal: false,
   connectionType: 'cellular',
};

const CONNECTED_ETHERNET: ConnectionStatus = {
   connected: true,
   metered: false,
   constrained: false,
   captivePortal: false,
   connectionType: 'ethernet',
};

const DISCONNECTED: ConnectionStatus = {
   connected: false,
   metered: false,
   constrained: false,
   captivePortal: false,
   connectionType: 'unknown',
};

const CONNECTED_UNKNOWN_POLICY: ConnectionStatus = {
   connected: true,
   metered: null,
   constrained: null,
   captivePortal: null,
   connectionType: 'ethernet',
};

beforeEach(() => {
   mockIPC((cmd) => {
      lastCmd = cmd;

      if (cmd === 'plugin:connectivity|connection_status') {
         return CONNECTED_WIFI;
      }
      return undefined;
   });
});

afterEach(() => {
   vi.restoreAllMocks();
   clearMocks();
});

describe('connectionStatus', () => {
   it('invokes the correct Tauri command', async () => {
      await connectionStatus();

      expect(lastCmd).toBe('plugin:connectivity|connection_status');
   });

   it('returns a wifi connection status', async () => {
      const status = await connectionStatus();

      expect(status.connected).toBe(true);
      expect(status.metered).toBe(false);
      expect(status.constrained).toBe(false);
      expect(status.connectionType).toBe('wifi');
   });

   it('returns a cellular connection status', async () => {
      mockIPC(() => { return CONNECTED_CELLULAR; });

      const status = await connectionStatus();

      expect(status.connected).toBe(true);
      expect(status.metered).toBe(true);
      expect(status.connectionType).toBe('cellular');
   });

   it('returns an ethernet connection status', async () => {
      mockIPC(() => { return CONNECTED_ETHERNET; });

      const status = await connectionStatus();

      expect(status.connected).toBe(true);
      expect(status.connectionType).toBe('ethernet');
   });

   it('returns a disconnected status', async () => {
      mockIPC(() => { return DISCONNECTED; });

      const status = await connectionStatus();

      expect(status.connected).toBe(false);
      expect(status.metered).toBe(false);
      expect(status.constrained).toBe(false);
      expect(status.connectionType).toBe('unknown');
   });

   it('returns constrained status when data is restricted', async () => {
      mockIPC(() => {
         return { ...CONNECTED_CELLULAR, constrained: true };
      });

      const status = await connectionStatus();

      expect(status.connected).toBe(true);
      expect(status.metered).toBe(true);
      expect(status.constrained).toBe(true);
   });

   it('returns null when connection policy cannot be determined', async () => {
      mockIPC(() => { return CONNECTED_UNKNOWN_POLICY; });

      const status = await connectionStatus();

      expect(status.connected).toBe(true);
      expect(status.metered).toBeNull();
      expect(status.constrained).toBeNull();
   });

   it('handles errors thrown by the backend', async () => {
      mockIPC(() => { throw new Error('unsupported'); });

      await expect(connectionStatus()).rejects.toThrow('unsupported');
   });
});

describe('supportedConnectionTypes', () => {
   it('invokes the correct Tauri command', async () => {
      mockIPC((cmd) => {
         lastCmd = cmd;

         if (cmd === 'plugin:connectivity|supported_connection_types') {
            return [ 'wifi', 'ethernet' ];
         }
         return undefined;
      });

      await supportedConnectionTypes();

      expect(lastCmd).toBe('plugin:connectivity|supported_connection_types');
   });

   it('returns the supported connection types', async () => {
      mockIPC(() => { return [ 'wifi', 'cellular' ]; });

      await expect(supportedConnectionTypes()).resolves.toEqual([ 'wifi', 'cellular' ]);
   });

   it('returns an empty array when no supported connection types are reported', async () => {
      mockIPC(() => { return []; });

      await expect(supportedConnectionTypes()).resolves.toEqual([]);
   });

   it('handles errors thrown by the backend', async () => {
      mockIPC(() => { throw new Error('unsupported'); });

      await expect(supportedConnectionTypes()).rejects.toThrow('unsupported');
   });
});

const NOT_YET_KNOWN_STATUS = 'connection status is not known yet';

const NOT_YET_KNOWN_SUPPORTED_TYPES = 'supported connection types are not known yet';

describe('isNotYetKnown', () => {
   it.each([
      [ 'connectionStatus', connectionStatus, NOT_YET_KNOWN_STATUS ],
      [ 'supportedConnectionTypes', supportedConnectionTypes, NOT_YET_KNOWN_SUPPORTED_TYPES ],
   ])('recognizes the rejection of %s before the first status', async (_label, query, message) => {
      mockIPC(() => { return Promise.reject(message); });

      await expect(query()).rejects.toSatisfy(isNotYetKnown);
   });

   it.each([
      [ 'an unsupported platform', 'connection status detection is not supported on this platform' ],
      [ 'a status detection failure', 'connection status detection failed: backend unavailable' ],
      [ 'a supported types detection failure', 'supported connection type detection failed: backend unavailable' ],
      [ 'a message that only contains it', `${NOT_YET_KNOWN_STATUS}: backend unavailable` ],
      [ 'an Error with the message', new Error(NOT_YET_KNOWN_STATUS) ],
      [ 'an object with the message', { message: NOT_YET_KNOWN_STATUS } ],
      [ 'null', null ],
      [ 'undefined', undefined ],
   ])('does not recognize %s', (_label, error) => {
      expect(isNotYetKnown(error)).toBe(false);
   });
});

const CONNECTION_STATUS_CHANGED_EVENT = 'connectivity://connection-status-changed';

const OBSERVE_COMMAND = 'plugin:connectivity|observe_connection_status';

interface StatusSnapshot {
   sequence: number;
   status: ConnectionStatus;
}

interface MockedInternals {
   runCallback: (id: number, data: unknown) => void;
}

interface StatusBackend {

   /** Every command invoked, in order. */
   commands: string[];

   /** The event name of each registered listener, by listener ID. */
   listeners: Map<number, string>;

   /** Delivers a status change event to the registered listeners. */
   emitStatus: (snapshot: StatusSnapshot) => void;
}

/**
 * Mocks the observe command and the event plugin. The event plugin is mocked here rather
 * than with `shouldMockEvents`, so the tests can check the event commands and which
 * listeners remain.
 */
function mockStatusBackend(observe: () => StatusSnapshot | null): StatusBackend {
   const commands: string[] = [],
         listeners = new Map<number, string>();

   mockIPC((cmd, args) => {
      commands.push(cmd);

      if (cmd === 'plugin:event|listen') {
         const { event, handler } = args as { event: string; handler: number };

         listeners.set(handler, event);
         return handler;
      }

      if (cmd === 'plugin:event|unlisten') {
         listeners.delete((args as { eventId: number }).eventId);
         return null;
      }

      return cmd === OBSERVE_COMMAND ? observe() : undefined;
   });

   return {
      commands,
      listeners,
      emitStatus: (payload) => {
         const internals = (window as unknown as { __TAURI_INTERNALS__: MockedInternals }).__TAURI_INTERNALS__;

         for (const [ id, event ] of listeners) {
            if (event === CONNECTION_STATUS_CHANGED_EVENT) {
               internals.runCallback(id, { event, id, payload });
            }
         }
      },
   };
}

describe('onConnectionStatusChanged', () => {
   it('listens to the change event before invoking the observe command', async () => {
      const backend = mockStatusBackend(() => {
         return { sequence: 1, status: CONNECTED_WIFI };
      });

      await onConnectionStatusChanged(() => { return undefined; });

      expect(backend.commands).toEqual([ 'plugin:event|listen', OBSERVE_COMMAND ]);
      expect([ ...backend.listeners.values() ]).toEqual([ CONNECTION_STATUS_CHANGED_EVENT ]);
   });

   it('calls the handler with the current status before resolving', async () => {
      const calls: string[] = [];

      mockStatusBackend(() => {
         return { sequence: 1, status: CONNECTED_WIFI };
      });

      await onConnectionStatusChanged((status) => { calls.push(status.connectionType); })
         .then(() => { calls.push('resolved'); });

      expect(calls).toEqual([ 'wifi', 'resolved' ]);
   });

   const firstChange: StatusSnapshot = { sequence: 1, status: CONNECTED_WIFI },
         secondChange: StatusSnapshot = { sequence: 2, status: DISCONNECTED };

   // The first event can reach the webview before or after the observe answer.
   it.each([
      [ 'after', [], [ firstChange, secondChange ] ],
      [ 'before', [ firstChange ], [ secondChange ] ],
   ])('calls the handler with the first event that arrives %s a null snapshot', async (_order, changesBefore, changesAfter) => {
      const received: ConnectionStatus[] = [];

      const backend = mockStatusBackend(() => {
         for (const change of changesBefore) {
            backend.emitStatus(change);
         }
         return null;
      });

      await onConnectionStatusChanged((status) => { received.push(status); });

      expect(received).toEqual(changesBefore.map((change) => { return change.status; }));

      for (const change of changesAfter) {
         backend.emitStatus(change);
      }

      expect(received).toEqual([ CONNECTED_WIFI, DISCONNECTED ]);
   });

   it('calls the handler for each later change', async () => {
      const received: ConnectionStatus[] = [];

      const backend = mockStatusBackend(() => {
         return { sequence: 1, status: CONNECTED_WIFI };
      });

      await onConnectionStatusChanged((status) => { received.push(status); });
      backend.emitStatus({ sequence: 2, status: DISCONNECTED });
      backend.emitStatus({ sequence: 3, status: CONNECTED_CELLULAR });

      expect(received).toEqual([ CONNECTED_WIFI, DISCONNECTED, CONNECTED_CELLULAR ]);
   });

   it.each([
      [ 'equal to', 3 ],
      [ 'older than', 2 ],
   ])('ignores an event whose sequence is %s the last one applied', async (_label, sequence) => {
      const received: ConnectionStatus[] = [];

      const backend = mockStatusBackend(() => {
         return { sequence: 3, status: CONNECTED_WIFI };
      });

      await onConnectionStatusChanged((status) => { received.push(status); });
      backend.emitStatus({ sequence, status: DISCONNECTED });

      expect(received).toEqual([ CONNECTED_WIFI ]);
   });

   it('ignores the snapshot when a newer event arrives first', async () => {
      const received: ConnectionStatus[] = [];

      const backend = mockStatusBackend(() => {
         backend.emitStatus({ sequence: 2, status: DISCONNECTED });
         return { sequence: 1, status: CONNECTED_WIFI };
      });

      await onConnectionStatusChanged((status) => { received.push(status); });
      backend.emitStatus({ sequence: 3, status: CONNECTED_ETHERNET });

      expect(received).toEqual([ DISCONNECTED, CONNECTED_ETHERNET ]);
   });

   it('stops calling the handler after the returned function is called', async () => {
      const received: ConnectionStatus[] = [];

      const backend = mockStatusBackend(() => {
         return { sequence: 1, status: CONNECTED_WIFI };
      });

      const unlisten = await onConnectionStatusChanged((status) => { received.push(status); });

      unlisten();
      backend.emitStatus({ sequence: 2, status: DISCONNECTED });

      expect(received).toEqual([ CONNECTED_WIFI ]);
      expect(backend.listeners.size).toBe(0);
   });

   it('rejects with the observe error and leaves no listener', async () => {
      const received: ConnectionStatus[] = [],
            error = new Error('connection status detection is not supported on this platform'),
            backend = mockStatusBackend(() => { throw error; });

      const subscription = onConnectionStatusChanged((status) => { received.push(status); });

      await expect(subscription).rejects.toBe(error);
      backend.emitStatus({ sequence: 1, status: CONNECTED_WIFI });

      expect(backend.commands).toEqual([ 'plugin:event|listen', OBSERVE_COMMAND, 'plugin:event|unlisten' ]);
      expect(backend.listeners.size).toBe(0);
      expect(received).toEqual([]);
   });

   it('rejects with an error the handler throws on the current status and leaves no listener', async () => {
      const error = new Error('handler failure');

      const backend = mockStatusBackend(() => {
         return { sequence: 1, status: CONNECTED_WIFI };
      });

      await expect(onConnectionStatusChanged(() => { throw error; })).rejects.toBe(error);

      expect(backend.listeners.size).toBe(0);
   });
});
