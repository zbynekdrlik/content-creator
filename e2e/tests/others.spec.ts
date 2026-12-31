import { type Page } from '@playwright/test';
import { type Clip, expect, fits, test } from './rig';

const QUESTION = /^Nie je tam už\?/;
const PIXEL = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==', 'base64');

/** Somebody has put out a video on TikTok by hand. */
async function byHand(page: Page, clip: Clip) {
  await page.route('https://pictures.invalid/**', (route) => route.fulfill({ contentType: 'image/png', body: PIXEL }));
  await clip.behave('tiktok', 'by-hand');
  await clip.open();
}

test('a clip that is on TikTok by hand does not go there again', async ({ page, clip }) => {
  await byHand(page, clip);
  const card = clip.card('tiktok');
  await card.getByRole('button', { name: 'Zverejniť' }).dblclick();
  await expect(card.getByText(QUESTION)).toBeVisible();
  const video = card.getByRole('listitem').filter({ hasText: 'Aká je tvoja rýchlosť?' });
  await expect(video.getByRole('link', { name: 'Otvoriť na TikToku' })).toHaveAttribute('href', 'https://www.tiktok.com/@ucet/video/by-hand');
  await expect(video.getByText(/29\.\s12\..*9:12/)).toBeVisible();
  await expect(video.locator('img')).toBeVisible();
  await fits(page);
  await expect(card.getByText('Čaká na zverejnenie')).toBeVisible();
  await card.getByRole('button', { name: 'Áno, už tam je' }).click();
  await expect(card.getByText('Zverejnené', { exact: true })).toBeVisible();
  await expect(card.getByText(QUESTION)).toHaveCount(0);
  expect(await clip.published('tiktok')).toHaveLength(0);
});

test('one that is not there goes out once, and only after the answer', async ({ page, clip }) => {
  await byHand(page, clip);
  const card = clip.card('tiktok');
  await card.getByRole('button', { name: 'Zverejniť' }).click();
  await card.getByRole('button', { name: 'Späť' }).click();
  await expect(card.getByText(QUESTION)).toHaveCount(0);
  expect(await clip.published('tiktok')).toHaveLength(0);
  await card.getByRole('button', { name: 'Zverejniť' }).click();
  await card.getByRole('button', { name: 'Nie je tam, zverejniť' }).dblclick();
  await expect(card.getByText('Zverejnené', { exact: true })).toBeVisible({ timeout: 15_000 });
  expect(await clip.published('tiktok')).toHaveLength(1);
});

test('a plan for TikTok asks too, and other services do not', async ({ page, clip }) => {
  await byHand(page, clip);
  const card = clip.card('tiktok');
  await card.getByRole('button', { name: 'Naplánovať' }).click();
  await card.getByLabel('Deň').fill('2027-01-20');
  await card.getByLabel('Čas na Slovensku').fill('19:00');
  await card.getByRole('button', { name: 'Potvrdiť plán' }).click();
  await expect(card.getByText(QUESTION)).toBeVisible();
  await expect(card.getByText('Naplánované', { exact: true })).toHaveCount(0);
  await card.getByRole('button', { name: 'Nie je tam, naplánovať' }).click();
  await expect(card.getByText('Naplánované', { exact: true })).toBeVisible();
  await card.getByRole('button', { name: 'Zrušiť plán' }).click();
  await expect(card.getByRole('button', { name: 'Zverejniť' })).toBeEnabled();

  const other = clip.card('instagram');
  await other.getByRole('button', { name: 'Zverejniť' }).click();
  await expect(other.getByText('Zverejnené', { exact: true })).toBeVisible({ timeout: 15_000 });
});

test('more at once: nothing goes before the answer', async ({ page, clip }) => {
  await byHand(page, clip);
  const together = page.getByRole('region', { name: 'Zverejniť naraz', exact: true });
  await together.getByLabel('Instagram').check();
  await together.getByLabel('TikTok').check();
  const press = together.getByRole('button', { name: 'Zverejniť vybrané' });
  await press.click();
  await expect(together.getByText(QUESTION)).toBeVisible();
  await fits(page);
  expect(await clip.published('instagram')).toHaveLength(0);
  await together.getByRole('button', { name: 'Áno, už tam je' }).click();
  await expect(together.getByLabel('TikTok')).toBeDisabled();
  await expect(together.getByLabel('Instagram')).toBeChecked();
  expect(await clip.published('instagram')).toHaveLength(0);
  await press.click();
  await expect(clip.card('instagram').getByText('Zverejnené', { exact: true })).toBeVisible({ timeout: 15_000 });
  expect(await clip.published('tiktok')).toHaveLength(0);
});

test('a list that cannot be read is told, and a person decides', async ({ clip, allow }) => {
  allow(/Failed to load resource.*500/);
  await clip.behave('tiktok', 'broken');
  await clip.open();
  const card = clip.card('tiktok');
  await card.getByRole('button', { name: 'Zverejniť' }).click();
  await expect(card.getByText(/^Zoznam videí na TikToku sa nepodarilo načítať/)).toBeVisible();
  expect(await clip.published('tiktok')).toHaveLength(0);
  await card.getByRole('button', { name: 'Nie je tam, zverejniť' }).click();
  await expect(card.getByText('Zverejnené', { exact: true })).toBeVisible({ timeout: 15_000 });
});
