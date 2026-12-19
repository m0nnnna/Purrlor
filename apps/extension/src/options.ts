import { parsePairing } from './lib';

/**
 * The pairing page. The user pastes the code Purrlor shows; it is checked with parsePairing and
 * stored in chrome.storage.local as `pairing: {port, token}`, which the worker picks up. The token
 * is never logged and never shown again: the page shows only the port. All text goes in through
 * textContent.
 */

type Pairing = { port: number; token: string };

export type OptionsState = { pairing: Pairing | null; rejected: boolean; connected: boolean };

export function describeState(s: OptionsState): { state: string; connection: string; notice: string } {
  // A 403 usually means Purrlor is pinned to another copy of this extension (for example one loaded
  // from another folder), so pasting the same code again would be refused again: a reset is needed.
  const notice = s.rejected
    ? 'Purrlor no longer accepts the saved code. Reset the pairing code in Purrlor (Settings → Desktop → Show my X timeline → Chrome extension) and paste the new code here.'
    : '';
  if (!s.pairing) return { state: 'Not paired', connection: '', notice };
  const { port } = s.pairing;
  return {
    state: `Paired with Purrlor on port ${port} (purrlor-pair:${port}:••••)`,
    connection: s.connected ? 'Connected' : 'Not connected. Is Purrlor running with the X timeline switched on?',
    notice,
  };
}

export function checkCode(text: string): { ok: true; pairing: Pairing } | { ok: false; error: string } {
  const pairing = parsePairing(text);
  if (pairing) return { ok: true, pairing };
  return {
    ok: false,
    error: 'That is not a Purrlor pairing code. It starts with purrlor-pair: and is copied from Purrlor in one piece.',
  };
}

function wire(): void {
  const el = (id: string) => document.getElementById(id)!;
  const input = el('code') as HTMLInputElement;
  const disconnect = el('disconnect') as HTMLButtonElement;
  const view: OptionsState = { pairing: null, rejected: false, connected: false };

  const render = () => {
    const v = describeState(view);
    el('state').textContent = v.state;
    el('connection').textContent = v.connection;
    el('notice').textContent = v.notice;
    disconnect.hidden = view.pairing === null;
  };

  const load = async () => {
    const r = await chrome.storage.local.get(['pairing', 'pairingRejected']);
    const p = parsePairing(
      r.pairing && typeof r.pairing === 'object'
        ? `purrlor-pair:${(r.pairing as Pairing).port}:${(r.pairing as Pairing).token}`
        : '',
    );
    view.pairing = p;
    view.rejected = r.pairingRejected === true;
    render();
  };

  const askStatus = () => {
    chrome.runtime.sendMessage({ type: 'status' }).then(
      (r: unknown) => {
        view.connected = r !== null && typeof r === 'object' && (r as { connected?: unknown }).connected === true;
        render();
      },
      () => {
        view.connected = false;
        render();
      },
    );
  };

  el('form').addEventListener('submit', (e) => {
    e.preventDefault();
    const r = checkCode(input.value);
    if (!r.ok) {
      el('error').textContent = r.error;
      return;
    }
    el('error').textContent = '';
    input.value = '';
    void chrome.storage.local
      .remove('pairingRejected')
      .then(() => chrome.storage.local.set({ pairing: r.pairing }));
  });

  disconnect.addEventListener('click', () => {
    void chrome.storage.local.remove(['pairing', 'pairingRejected']);
  });

  chrome.storage.onChanged.addListener((changes, area) => {
    if (area === 'local' && ('pairing' in changes || 'pairingRejected' in changes)) {
      view.connected = false;
      void load();
    }
  });

  const style = el('window-style') as HTMLSelectElement;
  void chrome.storage.local.get('windowStyle').then((r) => {
    style.value = r.windowStyle === 'minimized' ? 'minimized' : 'small';
  });
  style.addEventListener('change', () => {
    void chrome.storage.local.set({ windowStyle: style.value === 'minimized' ? 'minimized' : 'small' });
  });

  void load();
  askStatus();
  setInterval(askStatus, 2_000);
}

if (typeof chrome !== 'undefined' && chrome.runtime?.id) wire();
