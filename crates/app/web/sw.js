// Purrlor's service worker. It shows notifications and nothing else: it keeps no copy of anything and answers no
// requests, so it can't keep an old app alive. A new version takes over at once.
addEventListener('install', () => skipWaiting());
addEventListener('activate', (event) => event.waitUntil(clients.claim()));

/** A path on our own site, whatever was sent. */
const ours = (address) => {
  try {
    const url = new URL(address, location.origin);
    return url.origin === location.origin ? url.pathname : '/';
  } catch {
    return '/';
  }
};

// A push has to show something, or the browser says so itself in words of its own.
addEventListener('push', (event) => {
  let notice = {};
  try {
    notice = event.data.json();
  } catch {}
  const tag = String(notice.tag ?? '');
  event.waitUntil(registration.showNotification(String(notice.title || 'Purrlor'), {
    body: String(notice.body ?? ''),
    tag,
    // One for each channel, which rings again unless the server says it has just rung.
    renotify: !!tag && !notice.quiet,
    silent: !!notice.quiet,
    icon: '/icon-192.png',
    data: { url: ours(notice.url) },
  }));
});

addEventListener('notificationclick', (event) => {
  event.notification.close();
  const path = ours(event.notification.data?.url);
  event.waitUntil((async () => {
    // A tab with only a picture or another file in it isn't the app.
    const windows = await clients.matchAll({ type: 'window', includeUncontrolled: true });
    const open = windows.find(({ url }) => !/^\/(media|api)\//.test(new URL(url).pathname));
    if (!open) return clients.openWindow(path);
    await open.focus().catch(() => {});
    open.postMessage({ open: path });
  })());
});

// The push service gave this browser a new address.
addEventListener('pushsubscriptionchange', (event) => {
  event.waitUntil((async () => {
    const applicationServerKey = event.oldSubscription?.options.applicationServerKey;
    const subscription = event.newSubscription ?? (applicationServerKey && await registration.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey }));
    if (!subscription) return;
    const { endpoint, keys } = subscription.toJSON();
    await fetch('/api/v1/push/subscription', { method: 'PUT', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ endpoint, p256dh: keys.p256dh, auth: keys.auth }) });
  })());
});
