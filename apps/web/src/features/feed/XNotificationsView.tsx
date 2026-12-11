import { Icon } from '../../components/Icon';
import { useXNotifications, type XActionKind } from '../../desktop/xTimeline';
import { XNotificationCard } from './XNotificationCard';
import { XSignedOutNotice } from './XSignedOutNotice';
import './XTimeline.css';

/**
 * Your X notifications, read by the desktop app through the Chrome extension. XTimelineView mounts
 * it only while its Notifications view is selected, so leaving the view stops the extension's second
 * tab; `hidden` (the feed is behind a chat) stops it too.
 */
export function XNotificationsView({
  hidden,
  onOpenAction,
  onLogin,
}: {
  hidden: boolean;
  onOpenAction(kind: XActionKind): void;
  onLogin(): void;
}) {
  const n = useXNotifications(!hidden);

  if (!n.supported) {
    return (
      <p className="nu-feed__status" data-nu-role="x-notifications">
        Notifications need the Chrome extension source.
      </p>
    );
  }

  const failed = n.status === 'unreadable' || n.status === 'extensionOffline';
  return (
    <div data-nu-role="x-notifications">
      <div className="nu-x-timeline__bar">
        <span className="nu-x-timeline__label">Notifications</span>
        <button
          type="button"
          className="nu-main-pane__header-action"
          data-nu-role="x-notifications-refresh"
          title="Refresh X notifications"
          aria-label="Refresh X notifications"
          onClick={n.refresh}
        >
          <Icon name="refresh" size={17} />
        </button>
      </div>

      {n.status === 'signedOut' && <XSignedOutNotice message="Sign in to X in your browser to see notifications." onLogin={onLogin} />}

      {failed && (
        <div className="nu-x-timeline__notice" data-nu-role="x-notifications-unreadable">
          <p className="nu-feed__status">Couldn’t read X notifications, open it to check</p>
          <button type="button" className="nu-button nu-button--secondary" onClick={() => onOpenAction('notifications')}>
            Open X
          </button>
        </div>
      )}

      {(n.status === 'loading' || n.status === 'off') && n.items.length === 0 && (
        <p className="nu-feed__status" data-nu-role="x-notifications-loading">
          Loading X notifications…
        </p>
      )}

      {n.status === 'ok' && n.items.length === 0 && (
        <p className="nu-feed__status" data-nu-role="x-notifications-empty">
          No notifications yet.
        </p>
      )}

      {n.items.map((item) => (
        <XNotificationCard key={item.id} item={item} onOpen={n.openItem} />
      ))}
    </div>
  );
}
