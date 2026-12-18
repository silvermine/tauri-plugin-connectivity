import { describe, it, expect, beforeEach, afterEach } from 'vitest';
import { mockIPC, clearMocks } from '@tauri-apps/api/mocks';
import {
   connectionStatus,
   ConnectionStatus,
   isNotYetKnown,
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

afterEach(() => { return clearMocks(); });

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
