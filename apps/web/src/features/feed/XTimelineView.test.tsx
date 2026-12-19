import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import type { XSource } from '../../desktop/desktopBridge';
import type { XNotification, XPost, XStatus } from '../../desktop/xTimeline';
import { XTimelineView } from './XTimelineView';

const x = vi.hoisted(() => ({
  state: { status: 'loading' as XStatus, posts: [] as XPost[], unread: 0 },
  notes: { supported: true, status: 'loading' as XStatus, items: [] as XNotification[] },
  notesEnabled: [] as boolean[],
  notesRefresh: vi.fn(),
  openItem: vi.fn(),
  source: null as XSource | null,
  enabledCalls: [] as boolean[],
  refresh: vi.fn(),
  openAction: vi.fn(),
  openLogin: vi.fn(),
}));

vi.mock('../../desktop/xTimeline', () => ({
  useXSource: () => x.source,
  useXNotifications: (enabled: boolean) => {
    x.notesEnabled.push(enabled);
    return { ...x.notes, refresh: x.notesRefresh, openItem: x.openItem };
  },
  useXTimeline: (enabled: boolean) => {
    x.enabledCalls.push(enabled);
    return { ...x.state, refresh: x.refresh, openAction: x.openAction, openLogin: x.openLogin };
  },
}));

beforeEach(() => {
  x.state = { status: 'loading', posts: [], unread: 0 };
  x.notes = { supported: true, status: 'loading', items: [] };
  x.notesEnabled = [];
  x.enabledCalls = [];
  x.source = null;
  vi.clearAllMocks();
});
afterEach(cleanup);

const post: XPost = {
  id: '42',
  url: 'https://x.com/i/web/status/42',
  time: null,
  text: 'a post on X',
  author: { name: 'Luna', handle: 'luna', avatar: null },
  images: [],
  counts: { replies: 0, reposts: 0, likes: 0 },
  promoted: false,
};

describe('XTimelineView', () => {
  it('shows skeletons while loading', () => {
    const { container } = render(<XTimelineView hidden={false} />);
    expect(container.querySelector('[data-nu-role="post-skeletons"]')).not.toBeNull();
  });

  it('asks to log in when signed out, and Log in opens the login window', () => {
    x.state = { status: 'signedOut', posts: [], unread: 0 };
    x.source = 'window';
    render(<XTimelineView hidden={false} />);
    expect(screen.getByText('Log in to X to see your timeline')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Log in' }));
    expect(x.openLogin).toHaveBeenCalledTimes(1);
  });

  it('says Chrome for the signed-out notice with the extension source only', () => {
    x.state = { status: 'signedOut', posts: [], unread: 0 };
    x.source = 'extension';
    render(<XTimelineView hidden={false} />);
    expect(screen.getByText('Log in to X in Chrome')).toBeInTheDocument();
    expect(screen.queryByText('Log in to X to see your timeline')).toBeNull();
  });

  it('shows no signed-out copy or login button while the source is unknown', () => {
    x.state = { status: 'signedOut', posts: [], unread: 0 };
    x.source = null;
    const { container } = render(<XTimelineView hidden={false} />);
    expect(container.querySelector('[data-nu-role="x-signed-out"]')).toBeNull();
    expect(screen.queryByRole('button', { name: 'Log in' })).toBeNull();
  });

  it('shows the extension-offline notice and keeps cached posts below it', () => {
    x.state = { status: 'extensionOffline', posts: [post], unread: 0 };
    x.source = 'extension';
    const { container } = render(<XTimelineView hidden={false} />);
    const notice = container.querySelector('[data-nu-role="x-extension-offline"]')!;
    expect(notice).not.toBeNull();
    expect(notice.textContent).toContain("The Chrome extension isn't connected");
    expect(notice.textContent).toContain('Open Settings → Desktop to pair it, or switch to the built-in window.');
    expect(notice.textContent).toContain('Open Chrome with the Purrlor extension installed');
    expect(notice.textContent).toContain('check the pairing code in Settings');
    expect(screen.getByText('a post on X')).toBeInTheDocument();
    expect(container.querySelector('[data-nu-role="post-skeletons"]')).toBeNull();
  });

  it('says when X could not be read, and Open X opens it', () => {
    x.state = { status: 'unreadable', posts: [], unread: 0 };
    render(<XTimelineView hidden={false} />);
    expect(screen.getByText('Couldn’t read X, open it to check')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Open X' }));
    expect(x.openLogin).toHaveBeenCalledTimes(1);
  });

  it('says when the timeline is empty', () => {
    x.state = { status: 'ok', posts: [], unread: 0 };
    render(<XTimelineView hidden={false} />);
    expect(screen.getByText('Nothing on your X timeline yet')).toBeInTheDocument();
  });

  it('lists posts and passes card actions to openAction', () => {
    x.state = { status: 'ok', posts: [post], unread: 0 };
    const { container } = render(<XTimelineView hidden={false} />);
    expect(screen.getByText('a post on X')).toBeInTheDocument();
    fireEvent.click(container.querySelector('[data-nu-role="x-like"]')!);
    expect(x.openAction).toHaveBeenCalledWith('like', '42');
  });

  it('New post opens the compose window, and Refresh refreshes', () => {
    x.state = { status: 'ok', posts: [], unread: 0 };
    render(<XTimelineView hidden={false} />);
    fireEvent.click(screen.getByRole('button', { name: 'New post' }));
    expect(x.openAction).toHaveBeenCalledWith('compose');
    fireEvent.click(screen.getByRole('button', { name: 'Refresh X' }));
    expect(x.refresh).toHaveBeenCalledTimes(1);
  });

  it('shows cached posts, not skeletons, while loading', () => {
    x.state = { status: 'loading', posts: [post], unread: 0 };
    const { container } = render(<XTimelineView hidden={false} />);
    expect(screen.getByText('a post on X')).toBeInTheDocument();
    expect(container.querySelector('[data-nu-role="post-skeletons"]')).toBeNull();
  });

  it('shows the notice above the posts it still has when X could not be read', () => {
    x.state = { status: 'unreadable', posts: [post], unread: 0 };
    const { container } = render(<XTimelineView hidden={false} />);
    const notice = container.querySelector('[data-nu-role="x-unreadable"]')!;
    const card = screen.getByText('a post on X');
    expect(notice).not.toBeNull();
    expect(notice.compareDocumentPosition(card) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(container.querySelector('[data-nu-role="post-skeletons"]')).toBeNull();
  });

  it('shows the posts it still has when signed out, under the log in notice', () => {
    x.state = { status: 'signedOut', posts: [post], unread: 0 };
    x.source = 'window';
    render(<XTimelineView hidden={false} />);
    expect(screen.getByText('Log in to X to see your timeline')).toBeInTheDocument();
    expect(screen.getByText('a post on X')).toBeInTheDocument();
  });

  it('runs the reader only while on screen', () => {
    const { rerender } = render(<XTimelineView hidden={false} />);
    expect(x.enabledCalls[x.enabledCalls.length - 1]).toBe(true);
    rerender(<XTimelineView hidden />);
    expect(x.enabledCalls[x.enabledCalls.length - 1]).toBe(false);
  });

  describe('the view switch', () => {
    it('shows Timeline by default and mounts no notifications view', () => {
      const { container } = render(<XTimelineView hidden={false} />);
      expect(container.querySelector('[data-nu-role="x-view-switch"]')).not.toBeNull();
      expect(screen.getByRole('button', { name: /^Timeline/ })).toHaveAttribute('aria-pressed', 'true');
      expect(container.querySelector('[data-nu-role="x-notifications"]')).toBeNull();
      expect(x.notesEnabled).toEqual([]);
    });

    it('selecting Notifications mounts the notifications view and hides the posts; Timeline brings them back', () => {
      x.state = { status: 'ok', posts: [post], unread: 0 };
      x.notes = { supported: true, status: 'ok', items: [] };
      const { container } = render(<XTimelineView hidden={false} />);
      fireEvent.click(screen.getByRole('button', { name: /^Notifications/ }));
      expect(container.querySelector('[data-nu-role="x-notifications"]')).not.toBeNull();
      expect(x.notesEnabled[x.notesEnabled.length - 1]).toBe(true);
      expect(screen.queryByText('a post on X')).toBeNull();
      fireEvent.click(screen.getByRole('button', { name: /^Timeline/ }));
      expect(container.querySelector('[data-nu-role="x-notifications"]')).toBeNull();
      expect(screen.getByText('a post on X')).toBeInTheDocument();
    });

    it('shows the unread badge: 3, hidden at 0, 99+ past 99', () => {
      const badge = (c: HTMLElement) => c.querySelector('[data-nu-role="x-unread"]');
      x.state = { status: 'ok', posts: [], unread: 3 };
      const a = render(<XTimelineView hidden={false} />);
      expect(badge(a.container)?.textContent).toBe('3');
      a.unmount();
      x.state = { status: 'ok', posts: [], unread: 0 };
      const b = render(<XTimelineView hidden={false} />);
      expect(badge(b.container)).toBeNull();
      b.unmount();
      x.state = { status: 'ok', posts: [], unread: 99 };
      const c = render(<XTimelineView hidden={false} />);
      expect(badge(c.container)?.textContent).toBe('99');
      c.unmount();
      x.state = { status: 'ok', posts: [], unread: 120 };
      const d = render(<XTimelineView hidden={false} />);
      expect(badge(d.container)?.textContent).toBe('99+');
    });

    it('names the badge for screen readers and the switch as pressed buttons', () => {
      x.state = { status: 'ok', posts: [], unread: 3 };
      render(<XTimelineView hidden={false} />);
      expect(screen.getByRole('button', { name: 'Notifications, 3 unread' })).toHaveAttribute('aria-pressed', 'false');
      expect(screen.getByRole('button', { name: 'Timeline' })).toHaveAttribute('aria-pressed', 'true');
    });

    it('does not run the notifications read while hidden behind a chat', () => {
      const { rerender } = render(<XTimelineView hidden={false} />);
      fireEvent.click(screen.getByRole('button', { name: /^Notifications/ }));
      rerender(<XTimelineView hidden />);
      expect(x.notesEnabled[x.notesEnabled.length - 1]).toBe(false);
    });
  });
});
