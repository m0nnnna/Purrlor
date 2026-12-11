import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import type { XNotification, XNotificationsState } from '../../desktop/xTimeline';

const x = vi.hoisted(() => ({
  notes: { supported: true, status: 'loading', items: [] } as XNotificationsState,
  enabled: [] as boolean[],
  refresh: vi.fn(),
  openItem: vi.fn(),
  openAction: vi.fn(),
  openLogin: vi.fn(),
}));

vi.mock('../../desktop/xTimeline', () => ({
  useXNotifications: (enabled: boolean) => {
    x.enabled.push(enabled);
    return { ...x.notes, refresh: x.refresh, openItem: x.openItem };
  },
}));

import { XNotificationsView } from './XNotificationsView';

beforeEach(() => {
  x.notes = { supported: true, status: 'loading', items: [] };
  x.enabled = [];
  vi.clearAllMocks();
});
afterEach(cleanup);

const note = (over: Partial<XNotification> = {}): XNotification => ({
  id: 'n1',
  kind: 'like',
  text: 'liked your post',
  actors: [{ name: 'Luna', handle: 'luna', avatar: null }],
  time: null,
  postId: '77',
  url: 'https://x.com/i/web/status/77',
  ...over,
});

const view = (hidden = false) => render(<XNotificationsView hidden={hidden} onOpenAction={x.openAction} onLogin={x.openLogin} />);

describe('XNotificationsView', () => {
  it('runs the read while shown and not while hidden', () => {
    view();
    expect(x.enabled).toEqual([true]);
    cleanup();
    x.enabled = [];
    view(true);
    expect(x.enabled).toEqual([false]);
  });

  it('shows a loading note', () => {
    view();
    expect(screen.getByText('Loading X notifications…')).toBeInTheDocument();
  });

  it('asks to sign in to X in the browser when signed out', () => {
    x.notes = { supported: true, status: 'signedOut', items: [] };
    view();
    expect(screen.getByText('Sign in to X in your browser to see notifications.')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Log in' }));
    expect(x.openLogin).toHaveBeenCalledTimes(1);
  });

  it.each(['extensionOffline', 'unreadable'] as const)(
    'says it could not read on %s, and Open X opens the notifications page',
    (status) => {
      x.notes = { supported: true, status, items: [] };
      view();
      expect(screen.getByText('Couldn’t read X notifications, open it to check')).toBeInTheDocument();
      fireEvent.click(screen.getByRole('button', { name: 'Open X' }));
      expect(x.openAction).toHaveBeenCalledWith('notifications');
    }
  );

  it('says there are none when ok and empty', () => {
    x.notes = { supported: true, status: 'ok', items: [] };
    view();
    expect(screen.getByText('No notifications yet.')).toBeInTheDocument();
  });

  it('never shows a blank list for status off', () => {
    x.notes = { supported: true, status: 'off', items: [] };
    const { container } = view();
    expect(container.textContent).not.toBe('');
  });

  it('explains the extension source when unsupported', () => {
    x.notes = { supported: false, status: 'off', items: [] };
    view();
    expect(screen.getByText('Notifications need the Chrome extension source.')).toBeInTheDocument();
  });

  it('renders items as cards and a click opens the item', () => {
    const item = note();
    x.notes = { supported: true, status: 'ok', items: [item, note({ id: 'n2', kind: 'follow', postId: null, text: 'followed you' })] };
    const { container } = view();
    const cards = container.querySelectorAll('[data-nu-role="x-notification"]');
    expect(cards).toHaveLength(2);
    expect(cards[0]!.textContent).toContain('Luna');
    expect(cards[0]!.textContent).toContain('liked your post');
    expect(cards[0]!.querySelector('[data-nu-role="x-post-avatar"]')).toBeNull();
    fireEvent.click(cards[0]!.querySelector('button')!);
    expect(x.openItem).toHaveBeenCalledWith(item);
  });

  it('keeps showing the items it has under a notice when the read fails', () => {
    x.notes = { supported: true, status: 'unreadable', items: [note()] };
    const { container } = view();
    expect(screen.getByText('Couldn’t read X notifications, open it to check')).toBeInTheDocument();
    expect(container.querySelectorAll('[data-nu-role="x-notification"]')).toHaveLength(1);
  });

  it('refreshes', () => {
    x.notes = { supported: true, status: 'ok', items: [] };
    view();
    fireEvent.click(screen.getByRole('button', { name: 'Refresh X notifications' }));
    expect(x.refresh).toHaveBeenCalledTimes(1);
  });

  it('draws script-ish text as plain text and only https avatars', () => {
    const evil = '<img src=x onerror=alert(1)><script>boom()</script>';
    x.notes = {
      supported: true,
      status: 'ok',
      items: [note({ text: evil, actors: [{ name: '<b>Mal</b>', handle: 'm', avatar: 'http://evil.example/a.png' }] })],
    };
    const { container } = view();
    expect(container.querySelector('script')).toBeNull();
    expect(container.querySelector('b')).toBeNull();
    expect(container.querySelector('img')).toBeNull();
    expect(container.textContent).toContain(evil);
    x.notes = {
      supported: true,
      status: 'ok',
      items: [note({ actors: [{ name: 'A', handle: 'a', avatar: 'https://pbs.example/a.png' }] })],
    };
    cleanup();
    const second = view();
    const img = second.container.querySelector('img')!;
    expect(img.getAttribute('src')).toBe('https://pbs.example/a.png');
    expect(img.getAttribute('referrerpolicy')).toBe('no-referrer');
  });

  it('does not repeat the actors when the X summary line already starts with them', () => {
    x.notes = {
      supported: true,
      status: 'ok',
      items: [
        note({
          text: 'LUNA and Mo liked your post',
          actors: [
            { name: 'Luna', handle: 'l', avatar: null },
            { name: 'Mo', handle: 'm', avatar: null },
          ],
        }),
      ],
    };
    const { container } = view();
    const card = container.querySelector('[data-nu-role="x-notification"]')!;
    expect(card.textContent).toContain('LUNA and Mo liked your post');
    expect(card.querySelector('strong')).toBeNull();
    expect(card.textContent!.match(/luna/gi)).toHaveLength(1);
  });

  it('keys by id, so two items with the same text both render', () => {
    x.notes = { supported: true, status: 'ok', items: [note({ id: 'a' }), note({ id: 'b' })] };
    const { container } = view();
    expect(container.querySelectorAll('[data-nu-role="x-notification"]')).toHaveLength(2);
  });

  it('shows the actors joined and the time with the post card helper', () => {
    const t = new Date(Date.now() - 3 * 3_600_000).toISOString();
    x.notes = {
      supported: true,
      status: 'ok',
      items: [
        note({
          time: t,
          actors: [
            { name: 'Luna', handle: 'l', avatar: null },
            { name: 'Mo', handle: 'm', avatar: null },
            { name: 'Sam', handle: 's', avatar: null },
          ],
        }),
      ],
    };
    const { container } = view();
    expect(container.querySelector('[data-nu-role="x-notification"]')!.textContent).toContain('Luna, Mo and Sam');
    expect(container.querySelector('time')!.textContent).toBe('3h ago');
  });
});
