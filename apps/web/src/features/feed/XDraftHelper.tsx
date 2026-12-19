import { useState } from 'react';
import { copyImageToClipboard, type XDraftItem } from './xDraft';
import './PostComposer.css';

type CopyState = 'copied' | 'failed';

/**
 * Shown under the post box after an X draft opened with media: X's compose box takes pictures only
 * from the clipboard or its own attach button, so each photo gets a copy button. The user pastes into
 * X themselves; nothing here touches X's page.
 */
export function XDraftHelper({ items, onDismiss }: { items: XDraftItem[]; onDismiss(): void }) {
  const [copies, setCopies] = useState<Record<number, CopyState>>({});
  const videos = items.filter((item) => item.mimetype.startsWith('video/')).length;
  const tooMuch = items.length - videos > 4 || (videos > 0 && items.length > 1);
  let photoNumber = 0;

  const copy = async (index: number) => {
    try {
      await copyImageToClipboard(items[index].file);
      setCopies((prev) => ({ ...prev, [index]: 'copied' }));
    } catch {
      setCopies((prev) => ({ ...prev, [index]: 'failed' }));
    }
  };

  return (
    <div className="nu-x-helper" data-nu-role="x-draft-helper">
      <p className="nu-x-helper__title">X draft opened. Add your media in X, then press Post there.</p>
      <ul className="nu-x-helper__list">
        {items.map((item, index) => {
          if (!item.copyable) {
            return (
              <li key={index} className="nu-x-helper__item">
                Attach {item.name} with X&apos;s attach button
              </li>
            );
          }
          photoNumber += 1;
          const state = copies[index];
          return (
            <li key={index} className="nu-x-helper__item">
              <button type="button" className="nu-button" onClick={() => void copy(index)}>
                Copy photo {photoNumber}
              </button>
              {state && (
                <span className="nu-x-helper__status" role="status">
                  {state === 'copied' ? 'Copied. Press Ctrl+V in X' : "Couldn't copy. Attach it from the file you picked"}
                </span>
              )}
            </li>
          );
        })}
      </ul>
      {tooMuch && <p className="nu-x-helper__note">X takes four photos or one video per post</p>}
      <button type="button" className="nu-button" onClick={onDismiss}>
        Dismiss
      </button>
    </div>
  );
}
