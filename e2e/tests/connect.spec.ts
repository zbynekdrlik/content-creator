import type { Page } from '@playwright/test';
import { type Clip, expect, fits, putLogin, removeLogins, test, toConnect } from './rig';

test.beforeEach(() => removeLogins());

async function open(page: Page, clip: Clip) {
  await page.goto(`${toConnect}/#/${clip.slug}`);
  await expect(page.getByRole('heading', { name: clip.title })).toBeVisible();
  const card = clip.card('youtube');
  return { card, connect: card.getByRole('button', { name: 'Pripojiť YouTube' }) };
}

test('YouTube is connected by a key, and the clip goes out as private', async ({ page, clip }) => {
  const { card, connect } = await open(page, clip);
  await expect(card.getByText('Účet nie je pripojený.')).toBeVisible();
  await expect(card.getByText('Vyberte na nej kanál @ucet-youtube,')).toBeVisible();
  await expect(card.getByRole('button', { name: 'Zverejniť' })).toBeDisabled();
  await expect(page.getByRole('button', { name: 'Pripojiť YouTube' })).toHaveCount(1);
  await fits(page);

  const referers: string[] = [];
  page.on('request', (request) => referers.push(request.headers()['referer'] ?? ''));
  const visited: string[] = [];
  page.on('framenavigated', (frame) => visited.push(frame.url()));
  const consent = page.waitForRequest(/\/google\/consent/);
  await connect.click();
  // In the same tab, with the address that is written at Google.
  const asked = new URL((await consent).url()).searchParams;
  expect(asked.get('redirect_uri')).toBe(`${toConnect}/api/connect/youtube/back`);
  await expect(page.getByRole('status').filter({ hasText: 'YouTube je pripojený.' })).toBeVisible();
  await expect(page.getByRole('heading', { name: clip.title })).toBeVisible();
  await expect(page).toHaveURL(`${toConnect}/#/${clip.slug}`);
  await fits(page);
  // The code stays neither in the history nor with the next page.
  for (const told of [...visited, ...referers]) expect(told).not.toContain('code');

  await expect(connect).toHaveCount(0);
  await expect(card.getByText('Video sa nahrá ako súkromné,')).toBeVisible();
  await page.reload();
  await expect(card.getByText('Video sa nahrá ako súkromné,')).toBeVisible();
  await expect(page.getByText('YouTube je pripojený.')).toHaveCount(0);

  await card.getByRole('button', { name: 'Zverejniť' }).click();
  await expect(card.getByText('Video je na YouTube, ale nie je verejné. Treba ho ešte zverejniť v YouTube Studiu.')).toBeVisible();
  await expect(card.getByText('Video sa nahrá ako súkromné,')).toHaveCount(0);
  // Nobody but us sees it, so it is not called published.
  await expect(card.locator('.label')).toHaveText('Nahraté, nie je verejné');
  expect(await clip.published('youtube')).toHaveLength(1);

  await page.goBack();
  expect(page.url()).not.toContain('code');
});

test('a no at Google is told, and it can be tried again', async ({ page, clip }) => {
  const { card, connect } = await open(page, clip);
  await clip.behave('google', 'refuse');
  await connect.click();
  await expect(page.getByText('YouTube nie je pripojený: na stránke Google ste nahrávanie nepovolili.')).toBeVisible();
  await expect(page).toHaveURL(`${toConnect}/#/${clip.slug}`);
  await fits(page);
  await expect(card.getByText('Účet nie je pripojený.')).toBeVisible();
  await clip.behave('google', 'good');
  await connect.click();
  await expect(page.getByText('YouTube je pripojený.')).toBeVisible();
  await expect(card.getByRole('button', { name: 'Zverejniť' })).toBeEnabled();
});

test('a permission that is too wide is not taken', async ({ page, clip }) => {
  const { connect } = await open(page, clip);
  await clip.behave('youtube', 'too-much');
  await connect.click();
  await expect(page.getByText('povolenie by dovolilo viac než len nahrávať videá')).toBeVisible();
  await expect(connect).toBeEnabled();
});

test('a login that is over is connected again', async ({ page, clip }) => {
  putLogin('fake-refresh-old');
  const { card, connect } = await open(page, clip);
  await expect(card.getByRole('button', { name: 'Zverejniť' })).toBeEnabled();
  await expect(connect).toHaveCount(0);
  await card.getByRole('button', { name: 'Zverejniť' }).click();
  await expect(card.getByText('Prihlásenie na YouTube vypršalo alebo ho niekto zrušil.')).toBeVisible();
  await connect.click();
  await expect(page.getByText('YouTube je pripojený.')).toBeVisible();
  await expect(card.getByText(/vypršalo|znova pripojiť/)).toHaveCount(0);
  await card.getByRole('button', { name: 'Zverejniť' }).click();
  await expect(card.getByText('Nahraté, nie je verejné', { exact: true })).toBeVisible();
});

test('nobody loses a text on the way to Google', async ({ page, clip }) => {
  const { card, connect } = await open(page, clip);
  const other = clip.card('instagram');
  await other.getByLabel('Popis').fill('Rozpísané');
  await expect(connect).toBeDisabled();
  await expect(card.getByText('Najprv uložte rozpísané texty')).toBeVisible();
  // Also when it was written at another clip.
  await page.getByRole('link', { name: 'Všetky klipy' }).click();
  await page.getByRole('link', { name: clip.title }).click();
  await expect(connect).toBeDisabled();
  await other.getByRole('button', { name: 'Uložiť' }).click();
  await expect(connect).toBeEnabled();
  await expect(card.getByText('Najprv uložte rozpísané texty')).toHaveCount(0);
});

test('an account that was connected meanwhile stays', async ({ page, clip, allow }) => {
  const { card, connect } = await open(page, clip);
  putLogin('fake-refresh-0');
  allow(/status of 409/);
  await connect.click();
  // The page finds out by itself.
  await expect(connect).toHaveCount(0);
  await expect(card.getByRole('button', { name: 'Zverejniť' })).toBeEnabled();
  await expect(page).toHaveURL(`${toConnect}/#/${clip.slug}`);
});
