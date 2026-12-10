import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const state = vi.hoisted(() => ({
  bridge: null as null | { request: ReturnType<typeof vi.fn>; on: ReturnType<typeof vi.fn> },
  clearXCache: vi.fn(),
}));

vi.mock('../desktop/desktopBridge', () => ({ desktopBridge: () => state.bridge }));
vi.mock('../desktop/xTimeline', () => ({ clearXCache: state.clearXCache }));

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

  it('renders nothing without a bridge', () => {
    const { container } = render(<DesktopSettings />);
    expect(container.innerHTML).toBe('');
  });
});
