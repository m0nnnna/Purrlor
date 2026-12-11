import { useState } from 'react';
import { nameHue } from '../../components/Avatar';
import { Icon, type IconName } from '../../components/Icon';
import type { XActionKind, XPost } from '../../desktop/xTimeline';
import { formatPostTime } from './formatPostTime';
import './XTimeline.css';

const ACTIONS: { kind: Exclude<XActionKind, 'compose'>; label: string; icon: IconName }[] = [
  { kind: 'like', label: 'Like', icon: 'heart' },
  { kind: 'reply', label: 'Reply', icon: 'reply' },
  { kind: 'repost', label: 'Repost', icon: 'repost' },
  { kind: 'open', label: 'Open', icon: 'link' },
];

/**
 * The author's X picture (a checked https URL, drawn with no referrer, like the post's images), or
 * their initial when there is none or it doesn't load.
 */
export function XAvatar({
  name,
  src,
  className = 'nu-x-post__avatar',
  role = 'x-post-avatar',
}: {
  name: string;
  src: string | null;
  className?: string;
  role?: string;
}) {
  const [failed, setFailed] = useState<string | null>(null);
  if (src && failed !== src) {
    return (
      <img
        className={`nu-avatar ${className}`}
        data-nu-role={role}
        src={src}
        alt=""
        loading="lazy"
        referrerPolicy="no-referrer"
        onError={() => setFailed(src)}
      />
    );
  }
  return (
    <div
      className={`nu-avatar nu-avatar--fallback ${className}`}
      aria-hidden="true"
      style={{ ['--nu-avatar-hue' as string]: nameHue(name) }}
    >
      {name.trim().slice(0, 1).toUpperCase()}
    </div>
  );
}

const plural = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;

/**
 * One post from your X timeline, drawn as a Purrlor card. Everything in it came from X's page
 * through the desktop app, so it is shown the way docs/embeds.md rule 4 asks: the text as plain
 * text, images (and the author's picture) only from checked https URLs, never any of X's HTML. Every button only
 * asks for a small X window (`onAction`); Purrlor itself never does anything on X.
 */
export function XPostCard({ post, onAction }: { post: XPost; onAction(kind: XActionKind, id: string): void }) {
  const ts = post.time ? Date.parse(post.time) : NaN;
  const time = Number.isFinite(ts) ? new Date(ts) : null;
  const name = post.author.name || post.author.handle || 'X';
  const actions = post.promoted ? ACTIONS.filter((a) => a.kind === 'open') : ACTIONS;

  return (
    <article className="nu-post nu-x-post" data-nu-role="x-post">
      <XAvatar name={name} src={post.author.avatar} />
      <div className="nu-post__body">
        <header className="nu-post__meta">
          <span className="nu-post__author">{name}</span>
          {post.author.handle && <span className="nu-x-post__handle">@{post.author.handle}</span>}
          {post.promoted && (
            <span className="nu-post__badge" data-nu-role="x-promoted">
              Promoted
            </span>
          )}
          {time && (
            <time className="nu-post__time" dateTime={time.toISOString()} title={time.toLocaleString()}>
              {formatPostTime(ts)}
            </time>
          )}
        </header>
        {post.text && <div className="nu-post__text">{post.text}</div>}
        {post.images.length > 0 && (
          <div className={`nu-x-post__images nu-x-post__images--${post.images.length}`} data-nu-role="x-post-images">
            {post.images.map((src, i) => (
              <img key={`${i}`} className="nu-x-post__image" src={src} alt="" loading="lazy" referrerPolicy="no-referrer" />
            ))}
          </div>
        )}
        <p className="nu-x-post__counts" data-nu-role="x-post-counts">
          {plural(post.counts.replies, 'reply', 'replies')} · {plural(post.counts.reposts, 'repost', 'reposts')} ·{' '}
          {plural(post.counts.likes, 'like', 'likes')}
        </p>
        <div className="nu-post__actions">
          {actions.map((action) => (
            <button
              key={action.kind}
              type="button"
              className="nu-post__action"
              data-nu-role={`x-${action.kind}`}
              title={action.kind === 'open' ? 'Open on X' : `${action.label} on X`}
              onClick={() => onAction(action.kind, post.id)}
            >
              <Icon name={action.icon} size={15} />
              {action.label}
            </button>
          ))}
        </div>
      </div>
    </article>
  );
}
