import { readdirSync } from 'node:fs';
import { join } from 'node:path';
import { type Page } from '@playwright/test';
import { expect, fits, test } from './rig';

const video = () => join(process.env.E2E_FOLDER!, 'test.mp4');
const region = (page: Page, name: string) => page.getByRole('region', { name, exact: true });

/** Brings the test video and says the name of its folder. */
async function bring(page: Page, title: string, text: string): Promise<string> {
  await page.goto('/');
  await page.getByRole('link', { name: 'Pridať video' }).click();
  const form = region(page, 'Pridať video');
  const send = form.getByRole('button', { name: 'Nahrať video' });
  await expect(send).toBeDisabled();
  await form.getByLabel('Video na výšku, najviac 3 minúty a 1 GB').setInputFiles(video());
  await form.getByLabel('Názov').fill(title);
  await form.getByLabel('Popis pre všetky siete').fill(text);
  await fits(page);
  await send.click();
  await expect(page.getByRole('heading', { name: title })).toBeVisible({ timeout: 20_000 });
  return new URL(page.url()).hash.slice(2);
}

test('a video of our own gets one text and goes where a person chooses', async ({ page, clip }) => {
  // The slug is in the text, by which the fake is asked what is out.
  const text = `Jeden popis ${clip.slug} #viera`;
  await bring(page, 'Môj príbeh', text);
  for (const service of ['instagram', 'facebook', 'facebook2', 'youtube', 'tiktok'] as const) {
    await expect(clip.card(service).getByLabel('Popis')).toHaveValue(text);
  }
  await expect(clip.card('youtube').getByLabel('Názov')).toHaveValue('Môj príbeh');
  await expect.poll(() => page.locator('video.player').evaluate((v: HTMLVideoElement) => v.duration)).toBeGreaterThan(3);

  const together = region(page, 'Zverejniť naraz');
  const press = together.getByRole('button', { name: 'Zverejniť vybrané' });
  await expect(press).toBeDisabled();
  await together.getByLabel('Instagram').check();
  await together.getByLabel('TikTok').check();
  await fits(page);
  await press.click();
  for (const service of ['instagram', 'tiktok'] as const) {
    await expect(clip.card(service).getByText('Zverejnené', { exact: true })).toBeVisible({ timeout: 15_000 });
    expect(await clip.published(service)).toHaveLength(1);
  }
  for (const service of ['facebook', 'facebook2', 'youtube'] as const) {
    await expect(clip.card(service).getByText('Čaká na zverejnenie')).toBeVisible();
    expect(await clip.published(service)).toHaveLength(0);
  }
  await expect(together.getByLabel('TikTok')).toBeDisabled();
  // It is out somewhere, so it stays.
  await expect(region(page, 'Zahodiť video')).toHaveCount(0);

  await together.getByLabel('YouTube Shorts').check();
  await together.getByLabel('Facebook – druhá stránka').check();
  await together.getByRole('button', { name: 'Naplánovať vybrané' }).click();
  await together.getByLabel('Deň').fill('2027-01-20');
  await together.getByLabel('Čas na Slovensku').fill('19:00');
  await together.getByRole('button', { name: 'Potvrdiť plán' }).click();
  for (const service of ['youtube', 'facebook2'] as const) {
    await expect(clip.card(service).getByText(/^Vyjde\sv\sstredu\s20\.\s1\./)).toBeVisible();
    expect(await clip.published(service)).toHaveLength(0);
  }
  await expect(clip.card('facebook').getByRole('button', { name: 'Zverejniť' })).toBeEnabled();
  for (const service of ['youtube', 'facebook2'] as const) {
    await clip.card(service).getByRole('button', { name: 'Zrušiť plán' }).click();
    await expect(clip.card(service).getByRole('button', { name: 'Zverejniť' })).toBeEnabled();
  }
});

test('one that does not go is told, and the others go', async ({ page, clip }) => {
  await clip.behave('tiktok', 'refuse');
  await clip.open();
  const together = region(page, 'Zverejniť naraz');
  await together.getByLabel('TikTok').check();
  await together.getByLabel('Instagram').check();
  // A text that is not saved would not be the one that goes out.
  const text = clip.card('instagram').getByLabel('Popis');
  await text.fill('Iný');
  await expect(together.getByText('Najprv uložte zmenené texty.')).toBeVisible();
  await expect(together.getByRole('button', { name: 'Zverejniť vybrané' })).toBeDisabled();
  await text.fill(`Popis ${clip.slug} #viera #nádej`);
  await together.getByRole('button', { name: 'Zverejniť vybrané' }).click();
  await expect(clip.card('instagram').getByText('Zverejnené', { exact: true })).toBeVisible({ timeout: 15_000 });
  await expect(clip.card('tiktok').getByText('Nič sa nezverejnilo.')).toBeVisible();
  expect(await clip.published('tiktok')).toHaveLength(0);
});

test('a video that went nowhere can be thrown away', async ({ page, clip, allow }) => {
  // The player may still ask for the rest of the video when its folder goes.
  allow(/Failed to load resource.*404/);
  const slug = await bring(page, `Omyl ${clip.slug}`, 'Popis');
  const clips = () => readdirSync(join(process.env.E2E_FOLDER!, 'clips'));
  expect(clips()).toContain(slug);
  const part = region(page, 'Zahodiť video');
  await part.getByRole('button', { name: 'Zahodiť video' }).click();
  await part.getByRole('button', { name: 'Áno, zmazať' }).click();
  await expect(page.getByRole('heading', { name: 'Klipy' })).toBeVisible();
  await expect(page.getByText(`Omyl ${clip.slug}`)).toHaveCount(0);
  expect(clips()).not.toContain(slug);
  // A clip that nobody has brought here has no such key.
  await clip.open();
  await expect(region(page, 'Zahodiť video')).toHaveCount(0);
});

test('a break of the connection is gone over, and what is no video is told', async ({ page, clip, allow }) => {
  allow(/Failed to load resource/);
  let breaks = 2;
  await page.route('**/api/uploads/*?at=*', (route) => (breaks-- > 0 ? route.abort() : route.continue()));
  await bring(page, `Výpadok ${clip.slug}`, 'Popis');
  expect(breaks).toBeLessThan(0);

  await page.goto('/#pridat');
  const form = region(page, 'Pridať video');
  await form.getByLabel('Video na výšku, najviac 3 minúty a 1 GB').setInputFiles({ name: 'x.mp4', mimeType: 'video/mp4', buffer: Buffer.from('text') });
  await form.getByLabel('Názov').fill('Text');
  await form.getByLabel('Popis pre všetky siete').fill('Popis');
  await form.getByRole('button', { name: 'Nahrať video' }).click();
  await expect(form.getByText('Tento súbor nie je video, ktoré vieme prečítať.')).toBeVisible();
  // What was written is still there.
  await expect(form.getByLabel('Názov')).toHaveValue('Text');
});
