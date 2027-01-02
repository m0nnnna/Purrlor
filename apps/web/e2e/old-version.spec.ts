import { expect, test, type Page } from '@playwright/test';
import { clickMessageAction, message, openChannel, role, routePublicApi } from './app';
import { HOMESERVER, api, createSpaceWithChannel, createUser, latestEvents, sendText, type TestUser } from './matrix';

/**
 * The build under /old/ (`npm run build:old`, src/app/oldVersion.ts): this Purrlor beside the rebuilt
 * one, to read in and to move messages from. Whatever would write says where to go instead, and
 * nothing of it reaches the server.
 */
test.use({ baseURL: 'http://127.0.0.1:4174' });

const MOVED = 'Hey! Thanks for wanting to post or chat but please swap to the latest version for all interactions!';

async function signIn(page: Page, user: TestUser, path = '/old/'): Promise<string[]> {
  const written: string[] = [];
  page.on('request', (request) => {
    const url = new URL(request.url());
    if (request.method() !== 'GET' && /\/(send|state|redact|join|leave|createRoom|upload|profile)(\/|$)/.test(url.pathname) && !url.pathname.includes('/keys/')) written.push(`${request.method()} ${url.pathname}`);
  });
  await routePublicApi(page);
  await page.route('**/config.json', (route) => route.fulfill({ json: { homeserver: HOMESERVER } }));
  await page.goto(path);
  await page.getByLabel('Username').fill(user.localpart);
  await page.getByLabel('Password').fill(user.password);
  await page.getByRole('button', { name: 'Log in' }).click();
  await expect(role(page, 'old-version-bar')).toBeVisible();
  return written;
}

test('The old version is there to read, and says where to write', async ({ page }) => {
  const [alice, bob] = await Promise.all([createUser('alice'), createUser('bob')]);
  const { channelId, spaceName } = await createSpaceWithChannel(alice, [bob]);
  await sendText(bob, channelId, 'something from before');
  const written = await signIn(page, alice);
  await openChannel(page, spaceName, 'general');
  await expect(message(page, 'something from before')).toBeVisible();

  // Where one would write there is the notice, with the way over.
  await expect(role(page, 'composer')).toHaveCount(0);
  await expect(role(page, 'old-version-notice')).toContainText(MOVED);
  await expect(role(page, 'old-version-notice').getByRole('link')).toHaveAttribute('href', '/');
  await expect(role(page, 'old-version-bar').getByRole('link', { name: 'Latest version' })).toHaveAttribute('href', '/');

  // The app starts below the strip, not under it.
  const bar = (await role(page, 'old-version-bar').boundingBox())!;
  const rail = (await role(page, 'server-rail').boundingBox())!;
  expect(rail.y).toBeGreaterThanOrEqual(bar.y + bar.height - 1);

  // Looking around is nothing to be told off for.
  await role(page, 'server-rail-global-feed').click();
  await expect(role(page, 'old-version-notice')).toHaveCount(1);
  await page.waitForTimeout(1000);
  await expect(role(page, 'modal')).toHaveCount(0);

  // A reaction is stopped, and says so.
  await openChannel(page, spaceName, 'general');
  await clickMessageAction(message(page, 'something from before'), 'reaction-picker-toggle');
  await role(page, 'reaction-picker-panel').getByRole('button').first().click();
  await expect(role(page, 'modal').filter({ hasText: 'Purrlor has a new version' })).toContainText(MOVED);
  await role(page, 'modal-close').last().click();

  if (process.env.SHOTS) await page.screenshot({ path: `${process.env.SHOTS}/old-version.png` });
  expect(written).toEqual([]);
  expect((await latestEvents(alice, channelId)).some((event) => event.type === 'm.reaction')).toBe(false);
});

test('Moving messages leaves them where the new version picks them up', async ({ page }) => {
  const [alice, bob] = await Promise.all([createUser('alice'), createUser('bob')]);
  const dm = await api<{ room_id: string }>(alice, 'POST', '/createRoom', { preset: 'trusted_private_chat', is_direct: true, invite: [bob.userId] });
  await api(bob, 'POST', `/join/${encodeURIComponent(dm.room_id)}`, {});
  await api(alice, 'PUT', `/user/${encodeURIComponent(alice.userId)}/account_data/m.direct`, { [bob.userId]: [dm.room_id] });
  await sendText(bob, dm.room_id, 'psst from bob');

  await page.route('**/old-messages', (route) => route.fulfill({ contentType: 'text/html', body: '<h1>the new one</h1>' }));
  // As the new version sends people here.
  await signIn(page, alice, '/old/?move');
  await role(page, 'your-data-move-start').click();
  await page.waitForURL('**/old-messages');
  const [magic, whole, by] = await page.evaluate(async () => {
    const db = await new Promise<IDBDatabase>((done, fail) => {
      const asked = indexedDB.open('purrlor-move', 1);
      asked.onsuccess = () => done(asked.result);
      asked.onerror = () => fail(asked.error);
    });
    const { blob, by } = await new Promise<{ blob: Blob; by: string }>((done) => {
      const read = db.transaction('files').objectStore('files').get('moved');
      read.onsuccess = () => done(read.result as { blob: Blob; by: string });
    });
    const text = await blob.text();
    return [text.slice(0, 19), text, by];
  });
  expect(magic).toBe('purrlor messages 1\n');
  expect(whole).toContain('psst from bob');
  expect(by).toBe(alice.userId);
});
