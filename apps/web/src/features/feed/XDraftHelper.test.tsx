import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import type { XDraftItem } from './xDraft';
import { XDraftHelper } from './XDraftHelper';

const copy = vi.hoisted(() => ({ fn: vi.fn() }));
vi.mock('./xDraft', async (importOriginal) => ({
  ...(await importOriginal<typeof import('./xDraft')>()),
  copyImageToClipboard: copy.fn,
}));

const photo = (name: string): XDraftItem => ({ name, mimetype: 'image/webp', file: new Blob([name]), copyable: true });
const other = (name: string, mimetype = 'video/mp4'): XDraftItem => ({ name, mimetype, file: new Blob([name]), copyable: false });

afterEach(() => {
  cleanup();
  copy.fn.mockReset();
});

describe('XDraftHelper', () => {
  it('offers one Copy photo button per copyable item, numbered among the photos', () => {
    render(<XDraftHelper items={[photo('a.webp'), other('clip.mp4'), photo('b.webp')]} onDismiss={vi.fn()} />);
    expect(screen.getByRole('button', { name: 'Copy photo 1' })).toBeTruthy();
    expect(screen.getByRole('button', { name: 'Copy photo 2' })).toBeTruthy();
    expect(screen.queryByRole('button', { name: 'Copy photo 3' })).toBeNull();
  });

  it('copies that photo and says so', async () => {
    copy.fn.mockResolvedValue(undefined);
    const b = photo('b.webp');
    render(<XDraftHelper items={[photo('a.webp'), b]} onDismiss={vi.fn()} />);
    fireEvent.click(screen.getByRole('button', { name: 'Copy photo 2' }));
    await waitFor(() => expect(screen.getByText('Copied. Press Ctrl+V in X')).toBeTruthy());
    expect(copy.fn).toHaveBeenCalledWith(b.file);
  });

  it('says when copying failed', async () => {
    copy.fn.mockRejectedValue(new Error('nope'));
    render(<XDraftHelper items={[photo('a.webp')]} onDismiss={vi.fn()} />);
    fireEvent.click(screen.getByRole('button', { name: 'Copy photo 1' }));
    await waitFor(() => expect(screen.getByText("Couldn't copy. Attach it from the file you picked")).toBeTruthy());
  });

  it('names each item that cannot be copied, without a button', () => {
    render(<XDraftHelper items={[other('clip.mp4'), other('anim.gif', 'image/gif')]} onDismiss={vi.fn()} />);
    expect(screen.getByText("Attach clip.mp4 with X's attach button")).toBeTruthy();
    expect(screen.getByText("Attach anim.gif with X's attach button")).toBeTruthy();
    expect(screen.queryByRole('button', { name: /Copy photo/ })).toBeNull();
  });

  it('warns about more than four photos, and about a video with other media', () => {
    const five = ['1', '2', '3', '4', '5'].map((n) => photo(`${n}.webp`));
    const { unmount } = render(<XDraftHelper items={five} onDismiss={vi.fn()} />);
    expect(screen.getByText('X takes four photos or one video per post')).toBeTruthy();
    unmount();
    const { unmount: again } = render(<XDraftHelper items={[other('clip.mp4'), photo('a.webp')]} onDismiss={vi.fn()} />);
    expect(screen.getByText('X takes four photos or one video per post')).toBeTruthy();
    again();
    render(<XDraftHelper items={[photo('a.webp'), photo('b.webp')]} onDismiss={vi.fn()} />);
    expect(screen.queryByText('X takes four photos or one video per post')).toBeNull();
  });

  it('calls onDismiss', () => {
    const onDismiss = vi.fn();
    render(<XDraftHelper items={[photo('a.webp')]} onDismiss={onDismiss} />);
    fireEvent.click(screen.getByRole('button', { name: 'Dismiss' }));
    expect(onDismiss).toHaveBeenCalledOnce();
  });
});
