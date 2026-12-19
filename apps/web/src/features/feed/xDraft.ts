/** Helpers for the cross-poster: the X length counter, the draft text, and copying a photo as PNG. */

export const X_POST_LIMIT = 280;
export const X_LINK_LENGTH = 23;
/** The desktop puts at most this many code points into X's draft and cuts the rest. */
export const X_DRAFT_MAX = 1000;

/** X's length: code points, with every link counted as a fixed length. */
export function xDraftLength(text: string): number {
  const withLinks = text.replace(/https?:\/\/\S+/g, 'x'.repeat(X_LINK_LENGTH));
  return Array.from(withLinks).length;
}

export function buildXDraftText(body: string, link: string | null): string {
  const text = body.trim();
  if (link === null) return text;
  return text ? `${text}\n\n${link}` : link;
}

export type XDraftItem = { name: string; mimetype: string; file: Blob; copyable: boolean };

const COPYABLE = new Set(['image/jpeg', 'image/png', 'image/webp']);

export function xDraftItems(media: { file: Blob; name: string; mimetype: string }[]): XDraftItem[] {
  return media.map((m) => ({
    name: m.name,
    mimetype: m.mimetype,
    file: m.file,
    copyable: COPYABLE.has(m.mimetype),
  }));
}

/** Re-encode an image as PNG, the one image type the clipboard reliably takes. */
export async function toPngBlob(file: Blob): Promise<Blob> {
  const bitmap = await createImageBitmap(file);
  try {
    let blob: Blob | null;
    if (typeof OffscreenCanvas !== 'undefined') {
      const canvas = new OffscreenCanvas(bitmap.width, bitmap.height);
      const ctx = canvas.getContext('2d');
      if (!ctx) throw new Error('No canvas available.');
      ctx.drawImage(bitmap, 0, 0);
      blob = await canvas.convertToBlob({ type: 'image/png' });
    } else {
      const canvas = document.createElement('canvas');
      canvas.width = bitmap.width;
      canvas.height = bitmap.height;
      const ctx = canvas.getContext('2d');
      if (!ctx) throw new Error('No canvas available.');
      ctx.drawImage(bitmap, 0, 0);
      blob = await new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, 'image/png'));
    }
    if (!blob) throw new Error('Could not encode the image as PNG.');
    return blob;
  } finally {
    bitmap.close?.();
  }
}

export async function copyImageToClipboard(file: Blob): Promise<void> {
  if (!navigator.clipboard?.write || typeof ClipboardItem === 'undefined') {
    throw new Error('Copying images is not supported here.');
  }
  await navigator.clipboard.write([new ClipboardItem({ 'image/png': toPngBlob(file) })]);
}
