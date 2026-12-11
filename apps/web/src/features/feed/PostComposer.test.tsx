import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { Provider as JotaiProvider } from 'jotai';
import { MatrixClientContext } from '../../matrix/MatrixClientContext';
import { PostComposer, type ComposerTarget } from './PostComposer';
import { postLink } from '../../matrix/publicWeb';

const video = { kind: 'video', mimetype: 'video/mp4', name: 'a.mp4', file: new Blob(['x']), previewUrl: 'blob:v', tags: [] };
const image = { kind: 'image', mimetype: 'image/webp', name: 'a.webp', file: new Blob(['x']), previewUrl: 'blob:i', tags: [] };
const staging = vi.hoisted(() => ({
  staged: [] as unknown[],
  clear: vi.fn(),
  upload: vi.fn(),
}));
const x = vi.hoisted(() => ({
  enabled: true as boolean | null,
  bridge: {} as unknown,
  openXDraft: vi.fn(),
  publish: vi.fn(),
}));
vi.mock('../../desktop/desktopBridge', () => ({ desktopBridge: () => x.bridge }));
vi.mock('../../desktop/xTimeline', () => ({ useXEnabled: () => x.enabled, openXDraft: x.openXDraft }));
vi.mock('../../matrix/postPublishing', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../matrix/postPublishing')>()),
  publishToTarget: x.publish,
}));
vi.mock('./xDraft', async (importOriginal) => ({
  ...(await importOriginal<typeof import('./xDraft')>()),
  copyImageToClipboard: vi.fn(),
}));

vi.mock('./useStagedMedia', () => ({
  useStagedMedia: () => ({
    staged: staging.staged,
    preparing: false,
    savedBytes: 0,
    full: false,
    addPicked: vi.fn(),
    addFiles: vi.fn(),
    addPasted: vi.fn(),
    remove: vi.fn(),
    setTags: vi.fn(),
    clear: staging.clear,
    upload: staging.upload,
  }),
  StagedMediaPreviews: () => null,
}));
vi.mock('../../matrix/videos', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../matrix/videos')>()),
  probeVideo: () => new Promise(() => undefined),
}));
vi.mock('../../matrix/hooks/useOwnProfile', () => ({ useOwnProfile: () => ({ displayName: 'Me' }) }));
vi.mock('../../matrix/hooks/useEmoteLibrary', () => ({ useWithLibraryEmotes: (emotes: unknown) => emotes }));
vi.mock('../../matrix/hooks/useRoomMembers', () => ({ useRoomMembers: () => [] }));
vi.mock('../../matrix/hooks/useComposerEmbeds', () => ({
  useComposerEmbeds: () => ({ previews: [], remove: vi.fn(), reset: vi.fn(), prepare: vi.fn() }),
}));

const mx = { getUsers: () => [], getUserId: () => '@me:x' };
const globalTarget: ComposerTarget = { id: 'global', label: 'Global', isPublic: true, target: { kind: 'global' } };
const space = (isPublic: boolean): ComposerTarget => ({
  id: '!s',
  label: 'S',
  isPublic,
  target: { kind: 'space', space: { roomId: '!s' } as never },
});

function show(target: ComposerTarget, staged: unknown[]) {
  staging.staged = staged;
  return render(
    <JotaiProvider>
      <MatrixClientContext.Provider value={mx as never}>
        <PostComposer targets={[target]} placeholder="" />
      </MatrixClientContext.Provider>
    </JotaiProvider>
  );
}

beforeEach(() => {
  x.enabled = true;
  x.bridge = {};
  x.openXDraft.mockReset().mockResolvedValue(true);
  x.publish.mockReset().mockResolvedValue({ source: { roomId: '!feed' }, eventId: '$e1' });
  staging.clear.mockReset();
  staging.upload.mockReset().mockResolvedValue([]);
  localStorage.clear();
});

afterEach(() => {
  cleanup();
  staging.staged = [];
});

describe('PostComposer: also add to WATCH', () => {
  it('offers the switch, on, for a video going to the global feed', () => {
    show(globalTarget, [video]);
    const toggle = screen.getByText('Also add to WATCH').closest('[data-nu-role="post-composer-watch-toggle"]');
    expect(toggle).not.toBeNull();
    expect((toggle!.querySelector('input') as HTMLInputElement).checked).toBe(true);
  });

  it('offers it for a public Space too', () => {
    show(space(true), [video]);
    expect(screen.queryByText('Also add to WATCH')).not.toBeNull();
  });

  it('hides it for a members-only Space, whose media is encrypted', () => {
    show(space(false), [video]);
    expect(screen.queryByText('Also add to WATCH')).toBeNull();
  });

  it('hides it when the post has no video', () => {
    show(globalTarget, [image]);
    expect(screen.queryByText('Also add to WATCH')).toBeNull();
  });
});

const modeSelect = () => document.querySelector('[data-nu-role="x-draft-mode"]') as HTMLSelectElement | null;
const input = () => screen.getByRole('textbox') as HTMLTextAreaElement;
const type = (value: string) => fireEvent.change(input(), { target: { value } });
const submit = () => fireEvent.click(document.querySelector('[data-nu-role="feed-composer-submit"]')!);
const choose = (mode: string) => fireEvent.change(modeSelect()!, { target: { value: mode } });
const copyable = { kind: 'image', mimetype: 'image/webp', name: 'a.webp', file: new Blob(['x']), previewUrl: 'blob:i', tags: [] };

describe('PostComposer: X draft', () => {
  it('has no mode select in a browser or when X is off', () => {
    x.bridge = null;
    x.enabled = false;
    show(globalTarget, []);
    expect(modeSelect()).toBeNull();
    cleanup();
    x.bridge = {};
    x.enabled = false;
    show(globalTarget, []);
    expect(modeSelect()).toBeNull();
    cleanup();
    x.enabled = null;
    show(globalTarget, []);
    expect(modeSelect()).toBeNull();
  });

  it('offers the three modes, Purrlor first', () => {
    show(globalTarget, []);
    expect(modeSelect()!.value).toBe('purrlor');
    expect(Array.from(modeSelect()!.options).map((o) => [o.value, o.text])).toEqual([
      ['purrlor', 'Purrlor'],
      ['both', 'Purrlor + X draft'],
      ['x', 'X draft only'],
    ]);
  });

  it('in purrlor mode publishes and never opens X', async () => {
    show(globalTarget, []);
    type('hello');
    submit();
    await waitFor(() => expect(x.publish).toHaveBeenCalled());
    expect(x.openXDraft).not.toHaveBeenCalled();
    expect(document.querySelector('[data-nu-role="x-draft-counter"]')).toBeNull();
  });

  it('x mode posts nothing to Matrix, opens the draft, then clears', async () => {
    show(globalTarget, [copyable]);
    choose('x');
    type('  just x  ');
    submit();
    await waitFor(() => expect(x.openXDraft).toHaveBeenCalledWith('just x'));
    expect(x.publish).not.toHaveBeenCalled();
    expect(staging.upload).not.toHaveBeenCalled();
    await waitFor(() => expect(input().value).toBe(''));
    expect(staging.clear).toHaveBeenCalled();
    expect(screen.getByRole('button', { name: 'Copy photo 1' })).toBeTruthy();
  });

  it('x mode keeps text and media when X did not open', async () => {
    x.openXDraft.mockResolvedValue(false);
    show(globalTarget, [copyable]);
    choose('x');
    type('keep me');
    submit();
    await waitFor(() => expect(screen.getByText("Couldn't open X. Your text is kept.")).toBeTruthy());
    expect(input().value).toBe('keep me');
    expect(staging.clear).not.toHaveBeenCalled();
    expect(screen.queryByRole('button', { name: 'Copy photo 1' })).toBeNull();
  });

  it('both publishes first, then opens the draft with a link to the public post', async () => {
    show(globalTarget, []);
    choose('both');
    type('hi there');
    submit();
    await waitFor(() => expect(x.openXDraft).toHaveBeenCalled());
    expect(x.openXDraft).toHaveBeenCalledWith(`hi there\n\n${postLink('@me:x', '$e1')}`);
    expect(x.publish.mock.invocationCallOrder[0]).toBeLessThan(x.openXDraft.mock.invocationCallOrder[0]);
    await waitFor(() => expect(input().value).toBe(''));
  });

  it('both adds the Space room id to the link for a Space post', async () => {
    show(space(true), []);
    choose('both');
    type('in a space');
    submit();
    await waitFor(() => expect(x.openXDraft).toHaveBeenCalledWith(`in a space\n\n${postLink('@me:x', '$e1', '!s')}`));
  });

  it('both leaves the link out when its box is off, and for a members-only Space', async () => {
    show(globalTarget, []);
    choose('both');
    fireEvent.click(screen.getByLabelText('Add a link to the Purrlor post'));
    type('no link');
    submit();
    await waitFor(() => expect(x.openXDraft).toHaveBeenCalledWith('no link'));
    cleanup();
    x.openXDraft.mockClear();
    show(space(false), []);
    expect(document.querySelector('[data-nu-role="x-draft-link"]')).toBeNull();
    choose('both');
    type('members');
    submit();
    await waitFor(() => expect(x.openXDraft).toHaveBeenCalledWith('members'));
  });

  it('both opens no draft when publishing failed', async () => {
    x.publish.mockRejectedValue(new Error('boom'));
    show(globalTarget, []);
    choose('both');
    type('fails');
    submit();
    await waitFor(() => expect(screen.getByText('boom')).toBeTruthy());
    expect(x.openXDraft).not.toHaveBeenCalled();
    expect(input().value).toBe('fails');
  });

  it('both still clears the form when X did not open after a successful post', async () => {
    x.openXDraft.mockResolvedValue(false);
    show(globalTarget, []);
    choose('both');
    type('posted');
    submit();
    await waitFor(() => expect(screen.getByText("Posted. Couldn't open X.")).toBeTruthy());
    expect(input().value).toBe('');
  });

  it('counts X length and flags going over, without blocking', async () => {
    show(globalTarget, []);
    choose('x');
    type('a'.repeat(281));
    const counter = document.querySelector('[data-nu-role="x-draft-counter"]')!;
    expect(counter.textContent).toContain('281/280');
    expect(counter.className).toContain('over');
    expect(screen.getByText('Over 280: only an account that allows long posts can send this')).toBeTruthy();
    submit();
    await waitFor(() => expect(x.openXDraft).toHaveBeenCalled());
  });

  it('x mode says when the draft is over 1000 characters and will be cut, and still opens it', async () => {
    show(globalTarget, []);
    choose('x');
    type('a'.repeat(1000));
    expect(screen.queryByText(/will be cut/)).toBeNull();
    type('😺'.repeat(1001));
    expect(screen.getByText('Over 1000 characters: the X draft will be cut at 1000')).toBeTruthy();
    submit();
    await waitFor(() => expect(x.openXDraft).toHaveBeenCalled());
  });

  it('both mode explains a greyed-out Post button when the text is over Purrlor\'s 500', () => {
    show(globalTarget, []);
    choose('both');
    type('a'.repeat(500));
    expect(screen.queryByText(/Purrlor allows 500/)).toBeNull();
    type('a'.repeat(501));
    expect(screen.getByText('Purrlor allows 500 characters: shorten it, or choose X draft only')).toBeTruthy();
    expect((document.querySelector('[data-nu-role="feed-composer-submit"]') as HTMLButtonElement).disabled).toBe(true);
    choose('x');
    expect(screen.queryByText(/Purrlor allows 500/)).toBeNull();
  });

  it('remembers the mode across mounts, and ignores an unknown stored value', () => {
    show(globalTarget, []);
    choose('both');
    cleanup();
    show(globalTarget, []);
    expect(modeSelect()!.value).toBe('both');
    cleanup();
    localStorage.setItem('purrlor.xDraftMode', 'bogus');
    show(globalTarget, []);
    expect(modeSelect()!.value).toBe('purrlor');
  });

  it('keeps the helper after the form clears until it is dismissed', async () => {
    show(globalTarget, [copyable]);
    choose('x');
    type('with photo');
    submit();
    await waitFor(() => expect(screen.getByRole('button', { name: 'Copy photo 1' })).toBeTruthy());
    fireEvent.click(screen.getByRole('button', { name: 'Dismiss' }));
    expect(screen.queryByRole('button', { name: 'Copy photo 1' })).toBeNull();
  });
});
