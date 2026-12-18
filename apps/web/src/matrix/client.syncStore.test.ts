import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

// A sync store whose startup fails the way the desktop app's did: matrix-js-sdk's
// "selectQuery failed for sync".
const syncStartup = vi.fn<() => Promise<void>>();
const cryptoStartup = vi.fn(async () => {});
const initRustCrypto = vi.fn(async () => {});

vi.mock('matrix-js-sdk', () => ({
  IndexedDBStore: class {
    startup = syncStartup;
  },
  IndexedDBCryptoStore: class {
    startup = cryptoStartup;
  },
  createClient: () => ({ initRustCrypto, setMaxListeners: () => {}, stopClient: () => {} }),
}));
vi.mock('./sessionLock', () => ({ claimSession: async () => {} }));
vi.mock('./keySafety', () => ({
  enableKeySharing: () => true,
  keepKeyBackupRunning: () => () => {},
  requestPersistentStorage: async () => true,
}));

const session = { baseUrl: 'https://hs.test', accessToken: 't', userId: '@a:hs.test', deviceId: 'D' };

describe('initClient with an unreadable sync store', () => {
  let reload: ReturnType<typeof vi.fn>;
  let deleted: string[];

  beforeEach(() => {
    vi.resetModules();
    window.sessionStorage.clear();
    syncStartup.mockReset();
    reload = vi.fn();
    vi.stubGlobal('location', { ...window.location, reload });
    deleted = [];
    vi.stubGlobal('indexedDB', {
      deleteDatabase: (name: string) => {
        deleted.push(name);
        const req = {} as IDBOpenDBRequest;
        queueMicrotask(() => req.onsuccess?.call(req, new Event('success')));
        return req;
      },
    });
    vi.spyOn(console, 'error').mockImplementation(() => {});
  });

  afterEach(() => {
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  it('reloads to wipe only the sync store, then starts on the next boot', async () => {
    syncStartup.mockRejectedValueOnce(new Error('selectQuery failed for sync'));
    const { initClient } = await import('./client');
    void initClient(session);
    await vi.waitFor(() => expect(reload).toHaveBeenCalledTimes(1));
    expect(deleted).toEqual([]);

    // The next boot (a fresh page): the wipe runs first, then the store opens.
    vi.resetModules();
    syncStartup.mockResolvedValueOnce();
    const next = await import('./client');
    await expect(next.initClient(session)).resolves.toBeDefined();
    // The name matrix-js-sdk really opens, with its prefix.
    expect(deleted).toEqual(['matrix-js-sdk:nekous-sync-store']);
    expect(window.sessionStorage.getItem('nekous_sync_store_wipe_tried')).toBeNull();
  });

  it('shows the error instead of reloading again if the store still fails after the wipe', async () => {
    syncStartup.mockRejectedValue(new Error('selectQuery failed for sync'));
    const { initClient } = await import('./client');
    void initClient(session);
    await vi.waitFor(() => expect(reload).toHaveBeenCalledTimes(1));

    vi.resetModules();
    const next = await import('./client');
    await expect(next.initClient(session)).rejects.toThrow('selectQuery failed for sync');
    expect(reload).toHaveBeenCalledTimes(1);
  });
});
