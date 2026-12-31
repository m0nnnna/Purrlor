import { expect, type Locator, type Page } from '@playwright/test';
import { HOMESERVER, type TestUser } from './matrix';

/**
 * Driving the app. Selectors are the `data-nu-role` attributes the components carry, which exist
 * for theming and tests and don't change with wording or layout.
 */

export const role = (page: Page | Locator, name: string) => page.locator(`[data-nu-role="${name}"]`);

/** Opens the app locked to the test homeserver, as a deployment's `/config.json` would, at `path`. */
export async function openApp(page: Page, path = '/', config: Record<string, string> = {}): Promise<void> {
  // Anything the Content-Security-Policy blocks (deploy/security-headers.conf) shows in the output.
  page.on('console', (msg) => {
    if (msg.type() === 'error' && /Content Security Policy/i.test(msg.text())) console.log(`[csp] ${msg.text()}`);
  });
  await page.route('**/config.json', (route) => route.fulfill({ json: { homeserver: HOMESERVER, ...config } }));
  await page.goto(path);
}

const TOKEN_SERVER = process.env.E2E_TOKEN_SERVER ?? 'http://127.0.0.1:6168';

/**
 * The app's public API is the token server's; in a deployment nginx routes it there. `seen` gets the path of
 * every request. Two things that only happen here don't count: Playwright reusing a connection the token server
 * has just closed as idle ("socket hang up", tried again), and a test closing its page while the app, which asks
 * now and then who is online, still waits for an answer. That error would belong to no test and fail the run.
 */
export async function routePublicApi(page: Page, seen: string[] = []): Promise<void> {
  await page.route('**/api/public/**', async (route) => {
    const url = new URL(route.request().url());
    seen.push(url.pathname);
    for (let attempt = 1; ; attempt++) {
      try {
        const response = await route.fetch({ url: `${TOKEN_SERVER}${url.pathname}${url.search}` });
        await route.fulfill({ response });
        return;
      } catch (err) {
        if (page.isClosed() || /Failed to find browser context|has been closed|disposed/.test(String(err))) return;
        if (attempt >= 3 || !/socket hang up|ECONNRESET/.test(String(err))) throw err;
      }
    }
  });
}

export async function logIn(page: Page, user: TestUser, config?: Record<string, string>): Promise<void> {
  await openApp(page, '/', config);
  await expect(role(page, 'login-locked-homeserver')).toBeVisible();
  await page.getByLabel('Username').fill(user.localpart);
  await page.getByLabel('Password').fill(user.password);
  await page.getByRole('button', { name: 'Log in' }).click();
  // Signed in: the server rail on a wide screen, the bottom tab bar on a phone (which hides the rail).
  await expect(role(page, 'server-rail').or(role(page, 'mobile-tabs')).filter({ visible: true }).first()).toBeVisible();
}

/** Chat's top level (Direct messages and Spaces): the rail's Chat item, or the phone's Chat tab. */
export async function openChat(page: Page): Promise<void> {
  const tab = role(page, 'mobile-tab-chat');
  if (await tab.isVisible()) await tab.click();
  else await role(page, 'server-rail-chat').click();
  const back = role(page, 'chat-back');
  // Coming from Home or Feed, Chat returns to the Space you were in: go back up from it.
  await expect(back.or(role(page, 'chat-spaces'))).toBeVisible();
  if (await back.isVisible()) await back.click();
  await expect(role(page, 'chat-spaces')).toBeVisible();
}

/** Opens a Space from Chat's list. */
export async function openSpace(page: Page, spaceName: string): Promise<void> {
  await openChat(page);
  await page.locator(`[data-nu-role="chat-space"][aria-label="${spaceName}"]`).click();
}

export async function openChannel(page: Page, spaceName: string, channelName: string): Promise<void> {
  await openSpace(page, spaceName);
  // The name, not the row's middle: hovering a row shows its actions over its right half.
  await role(page, 'channel-list-item').filter({ hasText: channelName }).getByText(channelName, { exact: true }).click();
  // The read-only version has a notice in its place (old-version.spec.ts).
  await expect(role(page, 'composer-input').or(role(page, 'old-version-notice')).last()).toBeVisible();
}

export function message(page: Page, text: string): Locator {
  return role(page, 'timeline-message').filter({ hasText: text });
}

/**
 * Clicks one of a message's actions: opens them by clicking the message if they aren't open (in
 * its top left padding, clear of its picture, name and any link in its text), then clicks the
 * action. Retried, since the timeline can still be settling (scrolling to the newest message).
 */
export async function clickMessageAction(target: Locator, action: string): Promise<void> {
  await expect(async () => {
    if (!(await role(target, 'timeline-message-actions').isVisible())) {
      await target.click({ position: { x: 4, y: 1 }, timeout: 2000 });
    }
    await role(target, action).click({ timeout: 2000 });
  }).toPass({ timeout: 20_000 });
}

export async function send(page: Page, text: string): Promise<void> {
  const input = role(page, 'composer-input');
  await input.click();
  await input.fill(text);
  await input.press('Enter');
  await expect(message(page, text)).toBeVisible();
}

/** Waits for any window still opening (the `nu-window-in` animation, tokens.css) to settle, before
 *  measuring something inside it: mid-animation its box is still scaled. */
export async function windowsSettled(page: Page): Promise<void> {
  await page.waitForFunction(() =>
    document.getAnimations().every((a) => !(a instanceof CSSAnimation) || a.animationName !== 'nu-window-in' || a.playState === 'finished')
  );
}

/** Opens your own profile: the rail's Profile menu ("View profile"), or the phone's You tab. */
export async function openOwnProfile(page: Page): Promise<void> {
  const tab = role(page, 'mobile-tab-you');
  if (await tab.isVisible()) {
    await tab.click();
    return;
  }
  await role(page, 'server-rail-profile').click();
  await role(page, 'status-menu-view-profile').click();
}
