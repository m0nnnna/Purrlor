import type { MatrixClient } from 'matrix-js-sdk';

/**
 * Keeps a message's decryption key from being lost.
 *
 * A message fails to decrypt for good when the key is only on a device that can't hand it over. How
 * that happened here, and what each function below does about it:
 *
 *  - matrix-js-sdk switches off room key requests, so a device that missed a key (it wasn't known to
 *    the sender yet, was offline, or logged in later) could only get it from the server's key backup.
 *    `enableKeySharing` turns requests back on: it asks the account's other verified devices, which
 *    answer when they hold the key.
 *  - A device uploads its keys to the backup only while it trusts the backup. Left unverified ("Skip
 *    for now"), its keys stay on that machine alone. `keepKeyBackupRunning` re-checks so uploading
 *    starts as soon as this device is trusted, rather than only at the next restart.
 *  - Signing out, clearing data or wiping a stale store deleted the keys whether or not they were
 *    uploaded. `flushKeyBackup` / `getUnbackedUpKeyCount` let those paths upload first, and warn.
 *  - The browser may evict IndexedDB (and the keys in it) under storage pressure.
 *    `requestPersistentStorage` asks it not to.
 *
 * The Rust crypto engine is reached through the same non-public accessor decryptRetry.ts uses:
 * matrix-js-sdk exposes none of these on its public CryptoApi. Each function treats a missing
 * accessor as "can't tell" instead of throwing, so an SDK update can't break sign-in or sign-out.
 */

type RoomKeyCounts = { total: number; backedUp: number };
type OlmMachineLike = {
  roomKeyRequestsEnabled: boolean;
  roomKeyForwardingEnabled: boolean;
  roomKeyCounts(): Promise<RoomKeyCounts>;
};
type CryptoInternals = { olmMachine?: OlmMachineLike; checkKeyBackupAndEnable?: () => Promise<unknown> };

function internals(mx: MatrixClient): CryptoInternals | undefined {
  return (mx.getCrypto() as unknown as CryptoInternals | undefined) ?? undefined;
}

/** Whether this device asks its other devices for keys it's missing, and answers theirs. */
export function enableKeySharing(mx: MatrixClient): boolean {
  const machine = internals(mx)?.olmMachine;
  if (!machine) return false;
  machine.roomKeyRequestsEnabled = true;
  machine.roomKeyForwardingEnabled = true;
  return true;
}

/** How many of this device's keys exist nowhere else (not in the backup). Null when it can't tell. */
export async function getUnbackedUpKeyCount(mx: MatrixClient): Promise<number | null> {
  const machine = internals(mx)?.olmMachine;
  if (!machine) return null;
  try {
    const { total, backedUp } = await machine.roomKeyCounts();
    return Math.max(0, total - backedUp);
  } catch {
    return null;
  }
}

const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

/**
 * Makes sure the backup is running, then waits until every key is uploaded or `timeoutMs` passes.
 * Returns how many keys are still only on this device (0 = all safe), or null when it can't tell.
 */
export async function flushKeyBackup(mx: MatrixClient, timeoutMs = 15_000): Promise<number | null> {
  await internals(mx)?.checkKeyBackupAndEnable?.().catch(() => undefined);
  const deadline = Date.now() + timeoutMs;
  let remaining = await getUnbackedUpKeyCount(mx);
  while (remaining !== null && remaining > 0 && Date.now() < deadline) {
    await sleep(Math.min(1_000, Math.max(0, deadline - Date.now())));
    remaining = await getUnbackedUpKeyCount(mx);
  }
  return remaining;
}

const BACKUP_RECHECK_MS = 5 * 60 * 1000;

/** Re-checks the key backup now and every few minutes, so uploads start as soon as this device
 *  trusts the backup. Returns a function that stops it. */
export function keepKeyBackupRunning(mx: MatrixClient): () => void {
  const check = () => void internals(mx)?.checkKeyBackupAndEnable?.().catch(() => undefined);
  check();
  const timer = setInterval(check, BACKUP_RECHECK_MS);
  return () => clearInterval(timer);
}

/** Asks the browser to keep this origin's storage (the crypto database) rather than evict it. */
export async function requestPersistentStorage(): Promise<boolean> {
  try {
    const storage = navigator.storage;
    if (!storage?.persist) return false;
    return (await storage.persisted?.()) || (await storage.persist());
  } catch {
    return false;
  }
}
