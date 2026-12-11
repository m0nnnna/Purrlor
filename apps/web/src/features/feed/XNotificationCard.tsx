import type { XNotification, XNotificationKind } from '../../desktop/xTimeline';
import { formatPostTime } from './formatPostTime';
import { XAvatar } from './XPostCard';
import './XTimeline.css';

const KIND_LABEL: Record<XNotificationKind, string> = {
  like: 'Liked',
  repost: 'Reposted',
  reply: 'Replied',
  mention: 'Mentioned you',
  follow: 'Followed you',
  quote: 'Quoted',
  other: 'Notification',
};

/** Defence in depth: the hook already checks, the card draws only https pictures. */
function httpsOnly(v: string | null | undefined): string | null {
  return typeof v === 'string' && /^https:\/\//i.test(v) ? v : null;
}

/** "Luna", "Luna and Mo", "Luna, Mo and Sam". */
function joinNames(names: string[]): string {
  if (names.length <= 1) return names[0] ?? '';
  return `${names.slice(0, -1).join(', ')} and ${names[names.length - 1]}`;
}

/**
 * One notification from X, drawn as a plain card: the actors' names, X's own summary line, the
 * time. Everything is a React text node (never HTML) and only https avatars are drawn. There are no
 * like or repost buttons: clicking it only asks the desktop app to open it on X.
 */
export function XNotificationCard({ item, onOpen }: { item: XNotification; onOpen(item: XNotification): void }) {
  const ts = item.time ? Date.parse(item.time) : NaN;
  const time = Number.isFinite(ts) ? new Date(ts) : null;
  const names = item.actors.map((a) => a.name || a.handle).filter(Boolean);
  const who = joinNames(names);
  const first = item.actors[0];
  // X's summary line usually starts with the names already; show ours only when it does not carry them.
  const lead = first?.name || first?.handle || '';
  const showNames = who !== '' && !(lead !== '' && item.text.toLowerCase().includes(lead.toLowerCase()));
  const avatarName = first?.name || first?.handle || 'X';

  return (
    <article className="nu-x-notification" data-nu-role="x-notification" data-nu-kind={item.kind}>
      <button type="button" className="nu-x-notification__main" onClick={() => onOpen(item)}>
        <XAvatar name={avatarName} src={httpsOnly(first?.avatar)} className="nu-x-notification__avatar" role="x-notification-avatar" />
        <span className="nu-x-notification__body">
          <span className="nu-x-notification__line">
            {showNames && <strong className="nu-x-notification__who">{who}</strong>}
            {showNames && item.text ? ' ' : ''}
            {item.text || (!who ? KIND_LABEL[item.kind] : '')}
          </span>
          {time && (
            <time className="nu-post__time" dateTime={time.toISOString()} title={time.toLocaleString()}>
              {formatPostTime(ts)}
            </time>
          )}
        </span>
      </button>
    </article>
  );
}
