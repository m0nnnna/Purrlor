import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import type { XPost } from '../../desktop/xTimeline';
import { XPostCard } from './XPostCard';

afterEach(cleanup);

const post = (extra: Partial<XPost> = {}): XPost => ({
  id: '1234567890',
  url: 'https://x.com/i/web/status/1234567890',
  time: new Date(Date.now() - 5 * 60_000).toISOString(),
  text: 'hello from X',
  author: { name: 'Luna', handle: 'luna', avatar: null },
  images: [],
  counts: { replies: 1, reposts: 2, likes: 3 },
  promoted: false,
  ...extra,
});

describe('XPostCard', () => {
  it('shows the author, handle, time and counts', () => {
    const { container } = render(<XPostCard post={post()} onAction={() => undefined} />);
    expect(screen.getByText('Luna')).toBeInTheDocument();
    expect(screen.getByText('@luna')).toBeInTheDocument();
    expect(screen.getByText('5m ago')).toBeInTheDocument();
    expect(screen.getByText('hello from X')).toBeInTheDocument();
    expect(container.querySelector('[data-nu-role="x-post-counts"]')?.textContent).toBe('1 reply · 2 reposts · 3 likes');
  });

  it('shows markup in the text as literal text, never as elements', () => {
    const { container } = render(<XPostCard post={post({ text: '<img src=x onerror=alert(1)>' })} onAction={() => undefined} />);
    expect(screen.getByText('<img src=x onerror=alert(1)>')).toBeInTheDocument();
    expect(container.querySelector('img')).toBeNull();
  });

  it('shows the author’s picture without a referrer, apart from the post’s images', () => {
    const avatar = 'https://pbs.twimg.com/profile_images/1/luna_400x400.jpg';
    const { container } = render(
      <XPostCard post={post({ author: { name: 'Luna', handle: 'luna', avatar }, images: ['https://pbs.twimg.com/a.jpg'] })} onAction={() => undefined} />
    );
    const picture = container.querySelector('img[data-nu-role="x-post-avatar"]');
    expect(picture?.getAttribute('src')).toBe(avatar);
    expect(picture?.getAttribute('referrerpolicy')).toBe('no-referrer');
    expect(picture?.getAttribute('loading')).toBe('lazy');
    expect(container.querySelector('[data-nu-role="x-post-images"]')?.querySelectorAll('img')).toHaveLength(1);
    expect(container.querySelector('.nu-avatar--fallback')).toBeNull();
  });

  it('falls back to the initial when there is no picture or it fails to load', () => {
    const { container, rerender } = render(<XPostCard post={post()} onAction={() => undefined} />);
    expect(container.querySelector('img[data-nu-role="x-post-avatar"]')).toBeNull();
    expect(container.querySelector('.nu-avatar--fallback')?.textContent).toBe('L');

    rerender(
      <XPostCard post={post({ author: { name: 'Luna', handle: 'luna', avatar: 'https://pbs.twimg.com/broken.jpg' } })} onAction={() => undefined} />
    );
    const picture = container.querySelector('img[data-nu-role="x-post-avatar"]');
    expect(picture).not.toBeNull();
    fireEvent.error(picture as Element);
    expect(container.querySelector('img[data-nu-role="x-post-avatar"]')).toBeNull();
    expect(container.querySelector('.nu-avatar--fallback')?.textContent).toBe('L');
  });

  it('draws up to four images, lazily and without a referrer', () => {
    const images = ['https://pbs.twimg.com/a.jpg', 'https://pbs.twimg.com/b.jpg'];
    const { container } = render(<XPostCard post={post({ images })} onAction={() => undefined} />);
    const imgs = Array.from(container.querySelectorAll('img'));
    expect(imgs.map((img) => img.getAttribute('src'))).toEqual(images);
    for (const img of imgs) {
      expect(img.getAttribute('loading')).toBe('lazy');
      expect(img.getAttribute('referrerpolicy')).toBe('no-referrer');
      expect(img.getAttribute('alt')).toBe('');
    }
  });

  it('Like, Reply, Repost and Open call onAction with the post id', () => {
    const onAction = vi.fn();
    const { container } = render(<XPostCard post={post()} onAction={onAction} />);
    for (const kind of ['like', 'reply', 'repost', 'open'] as const) {
      fireEvent.click(container.querySelector(`[data-nu-role="x-${kind}"]`)!);
      expect(onAction).toHaveBeenLastCalledWith(kind, '1234567890');
    }
    expect(onAction).toHaveBeenCalledTimes(4);
  });

  it('labels a promoted post and offers only Open', () => {
    const { container } = render(<XPostCard post={post({ promoted: true })} onAction={() => undefined} />);
    expect(screen.getByText('Promoted')).toBeInTheDocument();
    expect(container.querySelector('[data-nu-role="x-open"]')).not.toBeNull();
    for (const kind of ['like', 'reply', 'repost']) {
      expect(container.querySelector(`[data-nu-role="x-${kind}"]`)).toBeNull();
    }
  });
});
