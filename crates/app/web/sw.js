// Purrlor's service worker. It shows notifications and takes what other apps share into the installed one. It keeps no
// copy of the app and answers no other request, so it can't keep an old app alive. A new version takes over at once.
addEventListener('install', (event) => {
  skipWaiting();
  // No other request waits for it to wake up. Browsers that can't do that can't share into an app either.
  if (event.addRoutes) event.waitUntil(event.addRoutes([{ condition: { requestMethod: 'GET' }, source: 'network' }, { condition: { urlPattern: new URLPattern({ pathname: '/api/*' }) }, source: 'network' }]).catch(() => {}));
});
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

// Something was shared into the installed app (share_target in manifest.webmanifest). The page takes it from the cache and
// asks where it is to go. Who installed the Purrlor before this one shares to its address, with its names, until their
// browser looks at the manifest again.
const SHARES = ['/share', '/share-target'];
const SHARED = 'purrlor-shared';
const takeShared = async (request) => {
  try {
    const form = await request.formData();
    const field = (name) => String(form.get(name) ?? form.get(`share_${name}`) ?? '').trim().slice(0, 20_000);
    const [subject, said, url] = ['title', 'text', 'url'].map(field);
    // Many put the link into the text as well.
    const text = [said, said.includes(url) ? '' : url].filter(Boolean).join('\n');
    const files = [...form.getAll('files'), ...form.getAll('share_media')].filter((file) => file instanceof File && /^(image|video)\//.test(file.type)).slice(0, 10);
    await caches.delete(SHARED);
    const cache = await caches.open(SHARED);
    await Promise.all(files.map((file, at) => cache.put(`/share/${at}`, new Response(file, { headers: { 'content-type': file.type } }))));
    const words = { at: Date.now(), subject, text, files: files.map((file, at) => ({ id: String(at), name: file.name, type: file.type, size: file.size })) };
    await cache.put('/share/words', Response.json(words));
  } catch (error) {
    console.warn('not shared:', error.message);
  }
  return Response.redirect('/', 303);
};
// Firefox has no InstallEvent at all, nor has Safari before 27, and naming it there would keep this whole worker from
// starting: then nothing shows notifications.
if (self.InstallEvent && 'addRoutes' in InstallEvent.prototype) {
  addEventListener('fetch', (event) => {
    if (event.request.method === 'POST' && SHARES.includes(new URL(event.request.url).pathname)) event.respondWith(takeShared(event.request));
  });
}
