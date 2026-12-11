import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';

/**
 * XTimelineView with the real hooks over a fake desktop bridge, for the hide/show order: the
 * notifications view's effect runs before the timeline's, so `xStartNotifications` reaches the
 * desktop before `xStart`. The fake desktop behaves like an older desktop that drops such an early
 * start (and so emits no `xNotifications` when the timeline starts), to show the view recovers
 * through its own restart without help from the desktop.
 */

type Listener = (data: unknown) => void;
const fake = vi.hoisted(() => ({
  bridge: null as null | { request: (method: string, params?: unknown) => Promise<unknown>; on: (event: string, l: Listener) => () => void },
}));

vi.mock('../../desktop/desktopBridge', () => ({ desktopBridge: () => fake.bridge }));

import { XTimelineView } from './XTimelineView';

function fakeDesktop() {
  const listeners = new Map<string, Set<Listener>>();
  const emit = (event: string, data: unknown) => listeners.get(event)?.forEach((l) => l(data));
  const log: string[] = [];
  let timeline = false;
  let notes = false;
  const notesState = () => ({ supported: true, status: notes ? 'loading' : 'off', items: [] });
  const timelineState = () => ({ status: timeline ? 'loading' : 'off', posts: [], unread: 0 });
  fake.bridge = {
    request: async (method: string) => {
      log.push(method);
      switch (method) {
        case 'xStart':
          timeline = true;
          emit('xPosts', timelineState());
          return null;
        case 'xStop':
          timeline = false;
          if (notes) {
            notes = false;
            emit('xNotifications', notesState());
          }
          return null;
        case 'xStartNotifications':
          // Dropped while the timeline is not running, as an older desktop did.
          if (!timeline || notes) return null;
          notes = true;
          emit('xNotifications', notesState());
          return null;
        case 'xStopNotifications':
          if (notes) {
            notes = false;
            emit('xNotifications', notesState());
          }
          return null;
        case 'xGetNotifications':
          return notesState();
        case 'xGetState':
          return timelineState();
        case 'xGetPairing':
          return { source: 'extension', code: null, connected: true, portBusy: false };
        default:
          return null;
      }
    },
    on: (event: string, l: Listener) => {
      let set = listeners.get(event);
      if (!set) listeners.set(event, (set = new Set()));
      set.add(l);
      return () => set.delete(l);
    },
  };
  return { log, started: () => ({ timeline, notes }) };
}

afterEach(() => {
  cleanup();
  fake.bridge = null;
});

describe('XTimelineView over the bridge', () => {
  it('starts the notifications read again after the feed is hidden and shown with Notifications selected', async () => {
    const desktop = fakeDesktop();
    const { rerender } = render(<XTimelineView hidden={false} />);
    await act(async () => undefined);
    fireEvent.click(screen.getByRole('button', { name: 'Notifications' }));
    await act(async () => undefined);
    expect(desktop.started()).toEqual({ timeline: true, notes: true });

    rerender(<XTimelineView hidden={true} />);
    await act(async () => undefined);
    expect(desktop.started()).toEqual({ timeline: false, notes: false });

    desktop.log.length = 0;
    rerender(<XTimelineView hidden={false} />);
    await act(async () => undefined);
    await act(async () => undefined);
    expect(desktop.log.lastIndexOf('xStartNotifications')).toBeGreaterThan(desktop.log.indexOf('xStart'));
    expect(desktop.started()).toEqual({ timeline: true, notes: true });
  });
});
