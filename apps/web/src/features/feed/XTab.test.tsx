import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { createStore, Provider } from 'jotai';
import { socialViewAtom } from '../../app/state/selection';

const x = vi.hoisted(() => ({ enabled: null as boolean | null }));

vi.mock('../../desktop/xTimeline', () => ({ useXEnabled: () => x.enabled }));
vi.mock('./XTimelineView', () => ({ XTimelineView: () => <div data-nu-role="x-timeline-stub" /> }));
vi.mock('../../matrix/feedBackground', () => ({ useFeedBackground: () => null }));
vi.mock('../../matrix/hooks/useMediaUrl', () => ({ useMediaUrl: () => undefined }));
vi.mock('../online/OnlineCount', () => ({ OnlineCount: () => null }));
vi.mock('../../matrix/MatrixClientContext', () => ({ useMatrixClient: () => ({ getUser: () => null }) }));
vi.mock('../../matrix/follows', () => ({ setFollowing: vi.fn() }));
vi.mock('../../matrix/hooks/useFollows', () => ({ useFollows: () => ({ users: [], spaces: [] }) }));
vi.mock('../../matrix/hooks/useSpaces', () => ({ useSpaces: () => [] }));
vi.mock('../../matrix/hooks/useHasNewPosts', () => ({ useHasNewPosts: () => false }));
vi.mock('../../matrix/hooks/useGlobalFeed', () => ({
  useGlobalFeed: () => ({
    posts: [],
    pending: [],
    loading: false,
    loadingMore: false,
    hasMore: false,
    error: null,
    directoryLoaded: true,
    publicSpaces: [],
    publicSpaceIds: new Set<string>(),
    refresh: vi.fn(),
    loadMore: vi.fn(),
    showNew: vi.fn(),
    addSource: vi.fn(),
  }),
}));
vi.mock('./ActivityView', () => ({ ActivityView: () => null }));
vi.mock('./GlobalPostList', () => ({ GlobalPostList: () => <div data-nu-role="global-post-list-stub" /> }));
vi.mock('./PostComposer', () => ({ PostComposer: () => null }));
vi.mock('./useComposerTargets', () => ({ useComposerTargets: () => [] }));
vi.mock('./useInfiniteScroll', () => ({ useInfiniteScroll: () => () => undefined }));
vi.mock('./useKeptScroll', () => ({ useKeptScroll: () => ({ ref: { current: null }, onScroll: () => undefined }) }));

import { GlobalFeedView } from './GlobalFeedView';
import { SocialNav } from './SocialNav';

function renderWith(ui: React.ReactNode, view: 'everyone' | 'x' = 'everyone') {
  const store = createStore();
  store.set(socialViewAtom, view);
  const result = render(<Provider store={store}>{ui}</Provider>);
  return { ...result, store };
}

beforeEach(() => {
  x.enabled = null;
});
afterEach(cleanup);

describe('the X tab', () => {
  it('shows the X tab and SocialNav row with the setting on, and selecting it mounts the X timeline', () => {
    x.enabled = true;
    const { container, store } = renderWith(
      <>
        <SocialNav />
        <GlobalFeedView />
      </>
    );
    expect(container.querySelector('[data-nu-role="social-nav-x"]')).not.toBeNull();
    const tab = container.querySelector('[data-nu-role="global-feed-tab-x"]')!;
    expect(tab).not.toBeNull();
    expect(screen.queryByText('Global feed')).toBeInTheDocument();
    expect(container.querySelector('[data-nu-role="x-timeline-stub"]')).toBeNull();
    fireEvent.click(tab);
    expect(store.get(socialViewAtom)).toBe('x');
    expect(container.querySelector('[data-nu-role="x-timeline-stub"]')).not.toBeNull();
  });

  it('hides the X tab and row while the setting is unknown or off', () => {
    for (const enabled of [null, false]) {
      x.enabled = enabled;
      const { container, unmount } = renderWith(
        <>
          <SocialNav />
          <GlobalFeedView />
        </>
      );
      expect(container.querySelector('[data-nu-role="social-nav-x"]')).toBeNull();
      expect(container.querySelector('[data-nu-role="global-feed-tab-x"]')).toBeNull();
      unmount();
    }
  });

  it('keeps a selected X tab while the setting is unknown, showing Everyone meanwhile, and resets it once it is off', () => {
    x.enabled = null;
    const { container, store, rerender } = renderWith(<GlobalFeedView />, 'x');
    expect(store.get(socialViewAtom)).toBe('x');
    expect(container.querySelector('[data-nu-role="x-timeline-stub"]')).toBeNull();
    expect(container.querySelector('[data-nu-role="global-post-list-stub"]')).not.toBeNull();

    x.enabled = true;
    act(() => rerender(<Provider store={store}><GlobalFeedView /></Provider>));
    expect(store.get(socialViewAtom)).toBe('x');
    expect(container.querySelector('[data-nu-role="x-timeline-stub"]')).not.toBeNull();

    x.enabled = false;
    act(() => rerender(<Provider store={store}><GlobalFeedView /></Provider>));
    expect(store.get(socialViewAtom)).toBe('everyone');
    expect(container.querySelector('[data-nu-role="x-timeline-stub"]')).toBeNull();
  });
});
