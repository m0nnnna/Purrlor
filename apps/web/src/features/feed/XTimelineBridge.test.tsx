import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';

const bridge = vi.hoisted(() => ({
  request: vi.fn(),
  on: vi.fn(() => () => undefined),
}));

vi.mock('../../desktop/desktopBridge', () => ({ desktopBridge: () => bridge }));

import { XTimelineView } from './XTimelineView';

const sent = (method: string) => bridge.request.mock.calls.filter((c) => c[0] === method).length;

afterEach(cleanup);

describe('the real X view with a bridge', () => {
  it('starts the notifications read on selecting Notifications, and stops it once on leaving and on unmount', async () => {
    bridge.request.mockImplementation(async (method: string) => {
      if (method === 'xGetPairing') return { source: 'extension', code: null, connected: true, portBusy: false };
      if (method === 'xGetNotifications') return { supported: true, status: 'ok', items: [] };
      return null;
    });
    const { unmount } = render(<XTimelineView hidden={false} />);
    expect(sent('xStart')).toBe(1);
    expect(sent('xStartNotifications')).toBe(0);
    fireEvent.click(screen.getByRole('button', { name: /^Notifications/ }));
    expect(sent('xStartNotifications')).toBe(1);
    await waitFor(() => expect(screen.getByText('No notifications yet.')).toBeInTheDocument());
    fireEvent.click(screen.getByRole('button', { name: 'Timeline' }));
    expect(sent('xStopNotifications')).toBe(1);
    unmount();
    expect(sent('xStopNotifications')).toBe(1);
    expect(sent('xStop')).toBe(1);
  });

  it('stops the notifications read on unmount while Notifications is showing', () => {
    bridge.request.mockClear();
    bridge.request.mockImplementation(async () => null);
    const { unmount } = render(<XTimelineView hidden={false} />);
    fireEvent.click(screen.getByRole('button', { name: /^Notifications/ }));
    unmount();
    expect(sent('xStartNotifications')).toBe(1);
    expect(sent('xStopNotifications')).toBe(1);
  });
});
