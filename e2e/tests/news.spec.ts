import type { Page } from '@playwright/test';
import { Clip, expect, fits, test } from './rig';

const fake = process.env.E2E_FAKE!;
const row = (page: Page) => page.getByRole('region', { name: 'Upozornenia' });
const notes = async (page: Page, phone: string): Promise<{ title: string; text: string; open: string }[]> =>
  (await page.request.get(`${fake}/fake/phone/${phone}`)).json();

/** The browser of the tests reaches no service of its maker, so the fake is that service. All else is
 * the browser's own, also the worker. */
async function phone(page: Page, name: string) {
  const device = await (await page.request.post(`${fake}/fake/phone/${name}`)).json();
  await page.context().grantPermissions(['notifications']);
  await page.addInitScript((device) => {
    const made = (key: ArrayBuffer) => ({
      endpoint: device.endpoint,
      options: { applicationServerKey: key },
      toJSON: () => device,
      unsubscribe: async () => {
        delete localStorage.service;
        return true;
      },
    }) as unknown as PushSubscription;
    PushManager.prototype.getSubscription = async () =>
      localStorage.service ? made(new Uint8Array(JSON.parse(localStorage.service)).buffer) : null;
    PushManager.prototype.subscribe = async (options) => {
      const key = new Uint8Array(options!.applicationServerKey as ArrayBuffer);
      localStorage.service = JSON.stringify([...key]);
      return made(key.buffer as ArrayBuffer);
    };
  }, device);
}

test('a phone is turned on, hears of a new clip and a finished edit, and is turned off', async ({ page, clip }) => {
  const name = `phone-${Date.now()}`;
  await phone(page, name);
  await page.goto('/');
  await expect(row(page).getByText('Keď pribudne video')).toBeVisible();
  await fits(page);
  await row(page).getByRole('button', { name: 'Zapnúť upozornenia' }).click();
  await expect(row(page).getByText('Upozornenia sú na tomto zariadení zapnuté.')).toBeVisible();
  await page.reload();
  await expect(row(page).getByRole('button', { name: 'Vypnúť upozornenia' })).toBeVisible();

  const second = new Clip(page);
  const of = async (one: Clip) => (await notes(page, name)).filter((note) => note.open === `/#/${one.slug}`).map(({ title, text }) => [title, text]);
  await expect.poll(() => of(second)).toEqual([['Pribudlo nové video', second.title]]);

  await clip.open();
  await clip.note('Menšie titulky');
  clip.take();
  clip.answer('Zmenšené');
  await expect.poll(() => of(clip)).toContainEqual(['Pripomienka má odpoveď', clip.title]);

  await page.goto('/');
  await row(page).getByRole('button', { name: 'Vypnúť upozornenia' }).click();
  await expect(row(page).getByRole('button', { name: 'Zapnúť upozornenia' })).toBeVisible();
  const third = new Clip(page);
  // The open page hears of it without a reload.
  await expect(page.getByText(third.title)).toBeVisible();
  await page.waitForTimeout(1000);
  expect(await of(third)).toEqual([]);
});

test('the page can be an application, and says how', async ({ page, clip }) => {
  expect(clip).toBeTruthy();
  const offer = () => page.evaluate(() => {
    const event = new Event('beforeinstallprompt') as Event & { prompt: () => void };
    event.prompt = () => { document.title = 'asked'; };
    dispatchEvent(event);
  });
  await page.goto('/');
  const manifest = await page.evaluate(async () => (await fetch(document.querySelector<HTMLLinkElement>('link[rel=manifest]')!.href)).json());
  expect(manifest).toMatchObject({ display: 'standalone', short_name: 'Klipy' });
  await row(page).getByText('Ako mať Klipy v mobile ako appku').click();
  await expect(row(page).getByText('tri bodky')).toBeVisible();
  await fits(page);
  const key = row(page).getByRole('button', { name: 'Pridať appku na plochu' });
  await expect(key).toHaveCount(0);
  await offer();
  await key.click();
  await expect(page).toHaveTitle('asked');
  await expect(key).toHaveCount(0);
});

test('an iPhone is told to install the page first', async ({ page, clip }) => {
  expect(clip).toBeTruthy();
  await page.addInitScript(() => {
    Object.defineProperty(navigator, 'userAgent', { get: () => 'Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X)' });
    delete (window as { PushManager?: unknown }).PushManager;
  });
  await page.goto('/');
  await expect(row(page).getByText('až keď si stránku pridáte na plochu')).toBeVisible();
  await expect(row(page).getByRole('button')).toHaveCount(0);
  await row(page).getByText('Ako mať Klipy v mobile ako appku').click();
  await expect(row(page).getByText('Ťuknite na Zdieľať')).toBeVisible();
  await fits(page);
});

test('a page that hears nothing any more can be loaded again with a key of its own', async ({ page, clip, allow }) => {
  allow(/Failed to load resource/);
  await page.route('**/api/clips', (route) => route.abort());
  await page.goto('/');
  const again = page.getByRole('button', { name: 'Načítať znova' });
  await expect(again).toBeVisible();
  await fits(page);
  await page.unroute('**/api/clips');
  await again.click();
  await expect(page.getByText(clip.title)).toBeVisible();
  await expect(again).toHaveCount(0);
});
