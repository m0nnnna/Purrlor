import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { MatrixClient } from 'matrix-js-sdk';
import {
  enableKeySharing,
  flushKeyBackup,
  getUnbackedUpKeyCount,
  keepKeyBackupRunning,
  requestPersistentStorage,
} from './keySafety';

function fakeClient(opts: { counts?: Array<{ total: number; backedUp: number }>; hasMachine?: boolean } = {}) {
  const counts = [...(opts.counts ?? [{ total: 0, backedUp: 0 }])];
  const olmMachine = {
    roomKeyRequestsEnabled: false,
    roomKeyForwardingEnabled: false,
    roomKeyCounts: vi.fn(async () => (counts.length > 1 ? counts.shift()! : counts[0]!)),
  };
  const crypto = {
    olmMachine: opts.hasMachine === false ? undefined : olmMachine,
    checkKeyBackupAndEnable: vi.fn(async () => null),
  };
  const mx = { getCrypto: () => crypto } as unknown as MatrixClient;
  return { mx, olmMachine, crypto };
}

describe('enableKeySharing', () => {
  it('turns on asking own devices for missing keys, and answering them', () => {
    const { mx, olmMachine } = fakeClient();
    expect(enableKeySharing(mx)).toBe(true);
    expect(olmMachine.roomKeyRequestsEnabled).toBe(true);
    expect(olmMachine.roomKeyForwardingEnabled).toBe(true);
  });

  it('reports false rather than throwing when the SDK internals are not there', () => {
    expect(enableKeySharing(fakeClient({ hasMachine: false }).mx)).toBe(false);
    expect(enableKeySharing({ getCrypto: () => undefined } as unknown as MatrixClient)).toBe(false);
  });
});

describe('getUnbackedUpKeyCount', () => {
  it('is total minus backed up', async () => {
    const { mx } = fakeClient({ counts: [{ total: 10, backedUp: 7 }] });
    expect(await getUnbackedUpKeyCount(mx)).toBe(3);
  });

  it('is null when it cannot tell', async () => {
    expect(await getUnbackedUpKeyCount(fakeClient({ hasMachine: false }).mx)).toBeNull();
  });
});

describe('flushKeyBackup', () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it('starts the backup and waits until every key is uploaded', async () => {
    const { mx, crypto } = fakeClient({
      counts: [
        { total: 5, backedUp: 1 },
        { total: 5, backedUp: 3 },
        { total: 5, backedUp: 5 },
      ],
    });
    const done = flushKeyBackup(mx, 10_000);
    await vi.advanceTimersByTimeAsync(5_000);
    expect(await done).toBe(0);
    expect(crypto.checkKeyBackupAndEnable).toHaveBeenCalled();
  });

  it('gives up at the timeout and says how many are still only on this device', async () => {
    const { mx } = fakeClient({ counts: [{ total: 5, backedUp: 2 }] });
    const done = flushKeyBackup(mx, 3_000);
    await vi.advanceTimersByTimeAsync(4_000);
    expect(await done).toBe(3);
  });

  it('returns null when the count is unavailable', async () => {
    const done = flushKeyBackup(fakeClient({ hasMachine: false }).mx, 1_000);
    await vi.advanceTimersByTimeAsync(2_000);
    expect(await done).toBeNull();
  });
});

describe('keepKeyBackupRunning', () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it('checks now, then again on an interval, until stopped', async () => {
    const { mx, crypto } = fakeClient();
    const stop = keepKeyBackupRunning(mx);
    await vi.advanceTimersByTimeAsync(0);
    expect(crypto.checkKeyBackupAndEnable).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(5 * 60 * 1000);
    expect(crypto.checkKeyBackupAndEnable).toHaveBeenCalledTimes(2);
    stop();
    await vi.advanceTimersByTimeAsync(10 * 60 * 1000);
    expect(crypto.checkKeyBackupAndEnable).toHaveBeenCalledTimes(2);
  });
});

describe('requestPersistentStorage', () => {
  it('asks the browser not to evict this origin', async () => {
    const persist = vi.fn(async () => true);
    vi.stubGlobal('navigator', { storage: { persist, persisted: async () => false } });
    expect(await requestPersistentStorage()).toBe(true);
    expect(persist).toHaveBeenCalled();
    vi.unstubAllGlobals();
  });

  it('is false without the API', async () => {
    vi.stubGlobal('navigator', {});
    expect(await requestPersistentStorage()).toBe(false);
    vi.unstubAllGlobals();
  });
});
