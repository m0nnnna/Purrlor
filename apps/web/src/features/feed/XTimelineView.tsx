import { PostSkeletons } from '../../components/Skeleton';
import { Icon } from '../../components/Icon';
import { useXSource, useXTimeline } from '../../desktop/xTimeline';
import { XPostCard } from './XPostCard';
import './XTimeline.css';

/**
 * The Feed's X tab: your own X home timeline, read by the desktop app (desktop/xTimeline.ts).
 * GlobalFeedView mounts it only while the X tab is the page showing, and `hidden` says when the
 * feed itself is behind a chat, so the desktop app's reader runs only while you can see it.
 */
export function XTimelineView({ hidden }: { hidden: boolean }) {
  const x = useXTimeline(!hidden);
  const source = useXSource();

  return (
    <>
      <div className="nu-x-timeline__bar" data-nu-role="x-timeline-bar">
        <span className="nu-x-timeline__label">Your X timeline</span>
        <button
          type="button"
          className="nu-main-pane__header-action"
          data-nu-role="x-refresh"
          title="Refresh X"
          aria-label="Refresh X"
          onClick={x.refresh}
        >
          <Icon name="refresh" size={17} />
        </button>
        <button type="button" className="nu-button nu-button--primary" data-nu-role="x-new-post" onClick={() => x.openAction('compose')}>
          <Icon name="pencil" size={15} />
          New post
        </button>
      </div>

      {x.status === 'signedOut' && source !== null && (
        <div className="nu-x-timeline__notice" data-nu-role="x-signed-out">
          <p className="nu-feed__status">{source === 'extension' ? 'Log in to X in Chrome' : 'Log in to X to see your timeline'}</p>
          <button type="button" className="nu-button nu-button--primary" onClick={x.openLogin}>
            Log in
          </button>
        </div>
      )}

      {x.status === 'extensionOffline' && (
        <div className="nu-x-timeline__notice" data-nu-role="x-extension-offline">
          <p className="nu-feed__status">The Chrome extension isn't connected</p>
          <p className="nu-field__hint">
            Open Chrome with the Purrlor extension installed and check the pairing code in Settings. Open Settings → Desktop to
            pair it, or switch to the built-in window.
          </p>
        </div>
      )}

      {x.status === 'unreadable' && (
        <div className="nu-x-timeline__notice" data-nu-role="x-unreadable">
          <p className="nu-feed__status">Couldn’t read X, open it to check</p>
          <button type="button" className="nu-button nu-button--secondary" onClick={x.openLogin}>
            Open X
          </button>
        </div>
      )}

      {x.status === 'ok' && x.posts.length === 0 && (
        <p className="nu-feed__status" data-nu-role="x-empty">
          Nothing on your X timeline yet
        </p>
      )}

      {/* Skeletons only with nothing to show yet; the posts seen last stay up while X is read again. */}
      {x.status === 'loading' && x.posts.length === 0 && <PostSkeletons />}

      {x.posts.map((post) => (
        <XPostCard key={post.id} post={post} onAction={x.openAction} />
      ))}
    </>
  );
}
