import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { act } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const state = vi.hoisted(() => ({
  bridge: null as null | { request: ReturnType<typeof vi.fn>; on: ReturnType<typeof vi.fn> },
  clearXCache: vi.fn(),
}));

vi.mock('../desktop/desktopBridge', () => ({ desktopBridge: () => state.bridge }));
vi.mock('../desktop/xTimeline', async (orig) => ({
  ...(await orig<typeof import('../desktop/xTimeline')>()),
  clearXCache: state.clearXCache,
}));

import { DesktopSettings } from './DesktopSettings';

function fakeBridge(settings: Record<string, unknown>, failSet = false) {
  state.bridge = {
    request: vi.fn(async (method: string) => {
      if (method === 'getInfo') return { version: '1.0.0', platform: 'win32', settings };
      if (method === 'setSetting' && failSet) throw new Error('nope');
      return null;
    }),
    on: vi.fn(() => () => undefined),
  };
  render(<DesktopSettings />);
}

const box = async () => (await screen.findByRole('checkbox', { name: 'Show my X timeline in the Feed' })) as HTMLInputElement;

describe('DesktopSettings X timeline', () => {
  afterEach(cleanup);
  beforeEach(() => {
    state.clearXCache.mockClear();
    state.bridge = null;
  });

  it('renders the checkbox unticked when the setting is false or missing', async () => {
    fakeBridge({ startWithWindows: false, closeToTray: true, xTimeline: false });
    expect((await box()).checked).toBe(false);
    expect(document.querySelector('[data-nu-role="desktop-x-timeline"]')).not.toBeNull();
  });

  it('treats a missing setting as off', async () => {
    fakeBridge({ startWithWindows: false, closeToTray: true });
    expect((await box()).checked).toBe(false);
  });

  it('ticking sends setSetting true and does not clear the cache', async () => {
    fakeBridge({ startWithWindows: false, closeToTray: true, xTimeline: false });
    fireEvent.click(await box());
    await waitFor(() =>
      expect(state.bridge!.request).toHaveBeenCalledWith('setSetting', { name: 'xTimeline', value: true })
    );
    expect((await box()).checked).toBe(true);
    expect(state.clearXCache).not.toHaveBeenCalled();
  });

  it('unticking sends false and clears the cache', async () => {
    fakeBridge({ startWithWindows: false, closeToTray: true, xTimeline: true });
    fireEvent.click(await box());
    await waitFor(() =>
      expect(state.bridge!.request).toHaveBeenCalledWith('setSetting', { name: 'xTimeline', value: false })
    );
    await waitFor(() => expect(state.clearXCache).toHaveBeenCalledTimes(1));
  });

  it('rolls back and keeps the cache when setSetting fails', async () => {
    fakeBridge({ startWithWindows: false, closeToTray: true, xTimeline: true }, true);
    fireEvent.click(await box());
    await screen.findByText('nope');
    expect((await box()).checked).toBe(true);
    expect(state.clearXCache).not.toHaveBeenCalled();
  });

  it('the checkbox hint names no source; it says nothing goes to the servers', async () => {
    fakeBridge({ startWithWindows: false, closeToTray: true, xTimeline: false });
    await box();
    const hint = document.querySelector('[data-nu-role="desktop-x-timeline-hint"]')!;
    expect(hint.textContent).toContain('Nothing goes to Purrlor’s servers');
    expect(hint.textContent).not.toMatch(/hidden window|signs this out/);
  });

  it('renders nothing without a bridge', () => {
    const { container } = render(<DesktopSettings />);
    expect(container.innerHTML).toBe('');
  });
});

const CODE = `purrlor-pair:47819:${'ab'.repeat(32)}`;
const NEW_CODE = `purrlor-pair:47819:${'cd'.repeat(32)}`;

describe('DesktopSettings X source and pairing', () => {
  const pairing = (over: Record<string, unknown> = {}) => ({
    source: 'extension',
    code: CODE,
    connected: false,
    portBusy: false,
    ...over,
  });
  let current: Record<string, unknown>;
  const on = { startWithWindows: false, closeToTray: true, xTimeline: true };

  function bridgeWith(settings: Record<string, unknown>, startPairing = pairing()) {
    current = startPairing;
    state.bridge = {
      request: vi.fn(async (method: string, params?: { source?: string }) => {
        if (method === 'getInfo') return { version: '1.0.0', platform: 'win32', settings };
        if (method === 'xGetPairing') return current;
        if (method === 'xSetSource') {
          current = { ...current, source: params?.source };
          return current;
        }
        if (method === 'xResetPairing') {
          current = { ...current, code: NEW_CODE, connected: false };
          return current;
        }
        return null;
      }),
      on: vi.fn(() => () => undefined),
    };
    return render(<DesktopSettings />);
  }
  const role = (r: string) => document.querySelector(`[data-nu-role="${r}"]`) as HTMLElement | null;
  const pairingCalls = () => state.bridge!.request.mock.calls.filter((c) => c[0] === 'xGetPairing').length;

  const realClipboard = Object.getOwnPropertyDescriptor(navigator, 'clipboard');
  afterEach(() => {
    if (realClipboard) Object.defineProperty(navigator, 'clipboard', realClipboard);
    else delete (navigator as unknown as Record<string, unknown>).clipboard;
    vi.useRealTimers();
    cleanup();
  });
  beforeEach(() => {
    state.bridge = null;
  });

  it('hides the source choice and pairing while the checkbox is off', async () => {
    bridgeWith({ ...on, xTimeline: false });
    await box();
    expect(role('desktop-x-source-extension')).toBeNull();
    expect(role('desktop-x-pairing-code')).toBeNull();
    expect(pairingCalls()).toBe(0);
  });

  it('shows the radios, the code in a read-only field and Not connected when on', async () => {
    bridgeWith(on);
    await screen.findByDisplayValue(CODE);
    const code = role('desktop-x-pairing-code') as HTMLInputElement;
    expect(code.readOnly).toBe(true);
    expect((role('desktop-x-source-extension') as HTMLInputElement).checked).toBe(true);
    expect((role('desktop-x-source-window') as HTMLInputElement).checked).toBe(false);
    expect(role('desktop-x-connected')!.textContent).toBe('Not connected');
    expect(screen.getByText('Chrome extension (use your normal browser, works with passkeys)')).toBeInTheDocument();
    expect(screen.getByText('Built-in window (username and password only)')).toBeInTheDocument();
  });

  it('describes the chosen source: the extension, or the built-in window and its sign-out', async () => {
    bridgeWith(on);
    await screen.findByDisplayValue(CODE);
    expect(role('desktop-x-source-hint')!.textContent).toBe(
      'Purrlor reads your X timeline through the Chrome extension in your browser. Nothing is stored on Purrlor’s servers.'
    );
    fireEvent.click(role('desktop-x-source-window')!);
    await waitFor(() => expect(role('desktop-x-source-hint')!.textContent).toContain('hidden window'));
    expect(role('desktop-x-source-hint')!.textContent).toBe(
      'Purrlor opens x.com in a hidden window on this PC with your own X login and shows the posts here. Nothing goes to Purrlor’s servers. Turning it off signs this out of X in Purrlor.'
    );
  });

  it('choosing the built-in window sends xSetSource and hides and forgets the code', async () => {
    bridgeWith(on);
    await screen.findByDisplayValue(CODE);
    fireEvent.click(role('desktop-x-source-window')!);
    await waitFor(() => expect(state.bridge!.request).toHaveBeenCalledWith('xSetSource', { source: 'window' }));
    await waitFor(() => expect(role('desktop-x-pairing-code')).toBeNull());
    expect(document.body.innerHTML).not.toContain(CODE);
  });

  it('Copy writes the code to the clipboard', async () => {
    const writeText = vi.fn(async () => undefined);
    Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true });
    bridgeWith(on);
    await screen.findByDisplayValue(CODE);
    fireEvent.click(screen.getByRole('button', { name: 'Copy' }));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith(CODE));
  });

  it('Reset pairing needs a second click, then sends xResetPairing and shows the new code', async () => {
    bridgeWith(on);
    await screen.findByDisplayValue(CODE);
    fireEvent.click(role('desktop-x-reset-pairing')!);
    expect(state.bridge!.request).not.toHaveBeenCalledWith('xResetPairing');
    fireEvent.click(role('desktop-x-reset-pairing')!);
    await waitFor(() => expect(state.bridge!.request).toHaveBeenCalledWith('xResetPairing'));
    await screen.findByDisplayValue(NEW_CODE);
  });

  it('says so instead of a code when the local port is busy', async () => {
    bridgeWith(on, pairing({ code: null, portBusy: true }));
    await screen.findByText(/couldn.t open its local port/);
    expect(screen.getByText(/ports 47819 to 47837/)).toBeInTheDocument();
    expect(role('desktop-x-pairing-code')).toBeNull();
  });

  it('follows connected while polling every 3 s and stops after unmount', async () => {
    vi.useFakeTimers();
    const view = bridgeWith(on);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(0);
    });
    expect(role('desktop-x-connected')!.textContent).toBe('Not connected');
    const before = pairingCalls();
    current = { ...current, connected: true };
    await act(async () => {
      await vi.advanceTimersByTimeAsync(3000);
    });
    expect(pairingCalls()).toBe(before + 1);
    expect(role('desktop-x-connected')!.textContent).toBe('Connected');
    view.unmount();
    const after = pairingCalls();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(10000);
    });
    expect(pairingCalls()).toBe(after);
  });

  it('does not poll with the window source', async () => {
    vi.useFakeTimers();
    bridgeWith(on, pairing({ source: 'window', code: null }));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(0);
    });
    const before = pairingCalls();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(9000);
    });
    expect(pairingCalls()).toBe(before);
    expect(role('desktop-x-pairing-code')).toBeNull();
  });

  it('keeps the old source, shows the error and keeps polling when xSetSource fails', async () => {
    vi.useFakeTimers();
    bridgeWith(on);
    const base = state.bridge!.request.getMockImplementation()!;
    state.bridge!.request.mockImplementation(async (method: string, params?: unknown) => {
      if (method === 'xSetSource') throw new Error('no switch');
      return base(method, params);
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(0);
    });
    fireEvent.click(role('desktop-x-source-window')!);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(0);
    });
    expect(screen.getByText('no switch')).toBeInTheDocument();
    expect((role('desktop-x-source-extension') as HTMLInputElement).checked).toBe(true);
    expect((role('desktop-x-source-window') as HTMLInputElement).checked).toBe(false);
    const before = pairingCalls();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(3000);
    });
    expect(pairingCalls()).toBe(before + 1);
    // a later successful poll clears the error
    expect(screen.queryByText('no switch')).toBeNull();
    expect(role('desktop-x-pairing-code')).not.toBeNull();
  });

  it('shows a fallback when the clipboard is missing or rejects, and Copied resets when the code changes', async () => {
    Object.defineProperty(navigator, 'clipboard', { value: undefined, configurable: true });
    bridgeWith(on);
    await screen.findByDisplayValue(CODE);
    fireEvent.click(screen.getByRole('button', { name: 'Copy' }));
    await screen.findByText('Couldn’t copy; select the code and copy it by hand');
    const writeText = vi.fn(async () => {
      throw new Error('denied');
    });
    Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true });
    fireEvent.click(screen.getByRole('button', { name: 'Copy' }));
    await waitFor(() => expect(writeText).toHaveBeenCalled());
    await screen.findByText('Couldn’t copy; select the code and copy it by hand');
    const ok = vi.fn(async () => undefined);
    Object.defineProperty(navigator, 'clipboard', { value: { writeText: ok }, configurable: true });
    fireEvent.click(screen.getByRole('button', { name: 'Copy' }));
    await screen.findByRole('button', { name: 'Copied' });
    fireEvent.click(role('desktop-x-reset-pairing')!);
    fireEvent.click(role('desktop-x-reset-pairing')!);
    await screen.findByDisplayValue(NEW_CODE);
    expect(screen.getByRole('button', { name: 'Copy' })).toBeInTheDocument();
  });

  it('a poll in flight before Reset cannot overwrite the later reply', async () => {
    vi.useFakeTimers();
    bridgeWith(on);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(0);
    });
    let release!: (v: unknown) => void;
    const stale = new Promise((r) => (release = r));
    const base = state.bridge!.request.getMockImplementation()!;
    let held = false;
    state.bridge!.request.mockImplementation(async (method: string, params?: unknown) => {
      if (method === 'xGetPairing' && !held) {
        held = true;
        return stale;
      }
      return base(method, params);
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(3000);
    });
    expect(held).toBe(true);
    fireEvent.click(role('desktop-x-reset-pairing')!);
    fireEvent.click(role('desktop-x-reset-pairing')!);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(0);
    });
    expect((role('desktop-x-pairing-code') as HTMLInputElement).value).toBe(NEW_CODE);
    await act(async () => {
      release(pairing());
      await vi.advanceTimersByTimeAsync(0);
    });
    expect((role('desktop-x-pairing-code') as HTMLInputElement).value).toBe(NEW_CODE);
  });
});
