import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  X_LINK_LENGTH,
  X_POST_LIMIT,
  buildXDraftText,
  copyImageToClipboard,
  xDraftItems,
  xDraftLength,
} from './xDraft';

describe('xDraftLength', () => {
  it('counts plain characters', () => {
    expect(xDraftLength('a'.repeat(10))).toBe(10);
  });

  it('counts an emoji as one character', () => {
    expect(xDraftLength('😀😀')).toBe(2);
  });

  it('counts every link as 23', () => {
    expect(xDraftLength('see https://example.com/very/long/path?x=1 ok')).toBe(X_LINK_LENGTH + 7);
  });

  it('exposes the limits', () => {
    expect(X_POST_LIMIT).toBe(280);
    expect(X_LINK_LENGTH).toBe(23);
  });
});

describe('buildXDraftText', () => {
  it('trims the body and appends the link after a blank line', () => {
    expect(buildXDraftText('  hi  ', 'https://purr.example/@a/post/1')).toBe(
      'hi\n\nhttps://purr.example/@a/post/1'
    );
  });

  it('leaves the link off when null', () => {
    expect(buildXDraftText('  hi  ', null)).toBe('hi');
  });

  it('returns an empty string for a blank body with no link', () => {
    expect(buildXDraftText('   ', null)).toBe('');
  });
});

describe('xDraftItems', () => {
  it('marks only jpeg, png and webp copyable, keeping order', () => {
    const mk = (name: string, mimetype: string) => ({ name, mimetype, file: new Blob(['x']) });
    const items = xDraftItems([
      mk('a.webp', 'image/webp'),
      mk('b.gif', 'image/gif'),
      mk('c.png', 'image/png'),
      mk('d.mp4', 'video/mp4'),
      mk('e.jpg', 'image/jpeg'),
      mk('f.webm', 'video/webm'),
    ]);
    expect(items.map((i) => [i.name, i.copyable])).toEqual([
      ['a.webp', true],
      ['b.gif', false],
      ['c.png', true],
      ['d.mp4', false],
      ['e.jpg', true],
      ['f.webm', false],
    ]);
  });
});

describe('copyImageToClipboard', () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  it('rejects when the clipboard API is missing', async () => {
    vi.stubGlobal('navigator', {});
    await expect(copyImageToClipboard(new Blob(['x']))).rejects.toThrow();
  });

  it('writes one ClipboardItem holding image/png', async () => {
    const png = new Blob(['png'], { type: 'image/png' });
    const write = vi.fn().mockResolvedValue(undefined);
    vi.stubGlobal('navigator', { clipboard: { write } });
    const ClipboardItemStub = vi.fn(function (this: { data: unknown }, data: unknown) {
      this.data = data;
    });
    vi.stubGlobal('ClipboardItem', ClipboardItemStub);
    vi.stubGlobal('createImageBitmap', vi.fn().mockResolvedValue({ width: 4, height: 3, close: vi.fn() }));
    const ctx = { drawImage: vi.fn() };
    vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(
      ctx as unknown as CanvasRenderingContext2D
    );
    vi.spyOn(HTMLCanvasElement.prototype, 'toBlob').mockImplementation((cb, type) => {
      expect(type).toBe('image/png');
      cb(png);
    });

    await copyImageToClipboard(new Blob(['jpg'], { type: 'image/jpeg' }));

    expect(write).toHaveBeenCalledTimes(1);
    const items = write.mock.calls[0][0] as { data: Record<string, Promise<Blob>> }[];
    expect(items).toHaveLength(1);
    expect(Object.keys(items[0].data)).toEqual(['image/png']);
    await expect(items[0].data['image/png']).resolves.toBe(png);
    expect(ctx.drawImage).toHaveBeenCalled();
  });
});
