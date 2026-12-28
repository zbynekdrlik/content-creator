import { copyFileSync, renameSync, statSync, utimesSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { SERVICES, expect, test, withoutAccounts } from './rig';

test('from the list to a clip that plays from any place', async ({ page, clip }) => {
  await page.goto('/');
  await expect(page.locator('.version')).toHaveText(/^v\d+\.\d+\.\d+$/);
  await expect(page.locator('footer')).toContainText('Manažérka');
  await page.getByRole('link', { name: clip.title }).click();
  await expect(page.getByRole('heading', { name: clip.title })).toBeVisible();

  const video = page.locator('video.player');
  await expect.poll(() => video.evaluate((v: HTMLVideoElement) => v.duration)).toBeCloseTo(4, 0);
  await video.evaluate(async (v: HTMLVideoElement) => {
    v.muted = true;
    v.currentTime = 2;
    await v.play();
  });
  await expect.poll(() => video.evaluate((v: HTMLVideoElement) => v.currentTime)).toBeGreaterThan(2.2);

  await page.goBack();
  await expect(page.getByRole('heading', { name: 'Klipy', exact: true })).toBeVisible();
});

test('nothing is wider than the screen', async ({ page, clip }) => {
  for (const open of [() => page.goto('/'), () => clip.open()]) {
    await open();
    await expect(page.getByText(clip.title)).toBeVisible();
    const over = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
    expect(over).toBeLessThanOrEqual(0);
  }
});

test('an edited text is saved and is there after a reload', async ({ page, clip }) => {
  const card = (await clip.open()).card('youtube');
  const publish = card.getByRole('button', { name: 'Zverejniť' });
  await expect(card.getByLabel('Popis')).toHaveValue(new RegExp(clip.slug));
  await expect(card.getByRole('button', { name: 'Uložiť' })).toBeDisabled();
  await card.getByLabel('Názov').fill('Nový názov');
  await card.getByLabel('Popis').fill('Nový popis\n#ľúbosť');
  await expect(card.getByText('Zmeny nie sú uložené.')).toBeVisible();
  await expect(publish).toBeDisabled();
  await card.getByRole('button', { name: 'Uložiť' }).click();
  await expect(publish).toBeEnabled();

  await page.reload();
  await expect(card.getByLabel('Názov')).toHaveValue('Nový názov');
  await expect(card.getByLabel('Popis')).toHaveValue('Nový popis\n#ľúbosť');
  // The other services have texts of their own.
  await expect(clip.card('instagram').getByLabel('Popis')).toHaveValue(new RegExp(clip.slug));
});

test('what is not saved yet survives a look at the list', async ({ page, clip }) => {
  const card = (await clip.open()).card('instagram');
  await card.getByLabel('Popis').fill('Rozpísané');
  await page.getByRole('link', { name: 'Všetky klipy' }).click();
  await page.getByRole('link', { name: clip.title }).click();
  await expect(card.getByLabel('Popis')).toHaveValue('Rozpísané');
  await expect(card.getByRole('button', { name: 'Uložiť' })).toBeEnabled();
});

test('a text that the service would refuse cannot be published', async ({ clip }) => {
  const card = (await clip.open()).card('instagram');
  await card.getByLabel('Popis').fill('#a '.repeat(31));
  await expect(card.getByText('Hashtagy: 31, povolených je najviac 30.')).toBeVisible();
  await card.getByRole('button', { name: 'Uložiť' }).click();
  await expect(card.getByText('Zmeny nie sú uložené.')).toBeHidden();
  await expect(card.getByRole('button', { name: 'Zverejniť' })).toBeDisabled();
});

test('the text for TikTok is copied', async ({ page, clip, context }) => {
  await context.grantPermissions(['clipboard-read', 'clipboard-write']);
  const card = (await clip.open()).card('tiktok');
  await card.getByRole('button', { name: 'Kopírovať popis' }).click();
  await expect(card.getByRole('button', { name: 'Skopírované' })).toBeVisible();
  expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(`Popis ${clip.slug} #viera #nádej`);
});

test('each service names the account where the clip goes', async ({ clip }) => {
  await clip.open();
  for (const service of SERVICES) {
    const account = clip.card(service).getByRole('link', { name: `@ucet-${service}`, exact: true });
    await expect(account).toHaveAttribute('href', `https://example.org/@ucet-${service}`);
  }
});

test('without an account the key is off, and the clip can be taken by hand', async ({ page, clip, context }) => {
  await context.grantPermissions(['clipboard-read', 'clipboard-write'], { origin: withoutAccounts });
  await page.goto(`${withoutAccounts}/#/${clip.slug}`);
  for (const service of SERVICES) {
    const card = clip.card(service);
    if (service === 'facebook') {
      await expect(card.getByText('Na Facebook sa video nahráva ručne')).toBeVisible();
      await expect(card.getByText('Nahráva sa ručne', { exact: true })).toBeVisible();
      await expect(card.getByRole('button', { name: 'Zverejniť' })).toHaveCount(0);
    } else {
      await expect(card.getByText('Účet nie je pripojený.')).toBeVisible();
      await expect(card.getByRole('button', { name: 'Zverejniť' })).toBeDisabled();
    }
    await card.getByRole('button', { name: 'Kopírovať popis' }).click();
    await expect(card.getByRole('button', { name: 'Skopírované' })).toBeVisible();
    const copied = await page.evaluate(() => navigator.clipboard.readText());
    expect(copied).toBe(`Popis ${clip.slug} #viera #nádej`);
    const download = page.waitForEvent('download');
    await card.getByRole('link', { name: 'Stiahnuť video' }).click();
    const file = await download;
    expect(file.suggestedFilename()).toBe(`${clip.slug}.mp4`);
    expect(statSync(await file.path()).size).toBe(statSync(clip.video).size);
  }
});

test('an account that may do more than publish is not used', async ({ page, clip }) => {
  await clip.behave('youtube', 'too-much');
  const card = (await clip.open()).card('youtube');
  await card.getByRole('button', { name: 'Zverejniť' }).click();
  await expect(card.getByText('Nič sa nezverejnilo.')).toBeVisible();
  await expect(card.getByText('smie viac než len nahrávať videá').first()).toBeVisible();
  const publish = card.getByRole('button', { name: 'Zverejniť' });
  await expect(publish).toBeDisabled();
  expect(await clip.published('youtube')).toHaveLength(0);

  // Connected anew, with nothing but the upload.
  await clip.behave('youtube', 'good');
  const now = new Date();
  utimesSync(join(process.env.E2E_FOLDER!, 'accounts', 'youtube.json'), now, now);
  await page.reload();
  await publish.click();
  await expect(card.getByText('Zverejnené', { exact: true })).toBeVisible();
});

test('a video that was changed has to be watched again', async ({ page, clip }) => {
  const card = (await clip.open()).card('instagram');
  const publish = card.getByRole('button', { name: 'Zverejniť' });
  await expect(publish).toBeEnabled();
  // Somebody puts a new video there; the page does not know yet, and the server refuses the press.
  const fresh = join(clip.folder, 'fresh');
  copyFileSync(clip.video, fresh);
  writeFileSync(fresh, 'free', { flag: 'a' });
  renameSync(fresh, clip.video);
  const text = await card.getByLabel('Popis').inputValue();
  const answer = await page.request.post(`/api/clips/${clip.slug}/instagram/publish`, {
    data: { seen: { title: '', text }, fingerprint: await clip.watched() },
  });
  expect([answer.status(), await answer.json()]).toEqual([409, { why: 'videochanged' }]);

  // Any change makes the page look again.
  await clip.card('youtube').getByLabel('Popis').fill('x');
  await clip.card('youtube').getByRole('button', { name: 'Uložiť' }).click();
  await expect(page.getByText('Video sa medzitým zmenilo.')).toBeVisible();
  await expect(publish).toBeDisabled();
  await page.getByRole('button', { name: 'Prehrať nové video' }).click();
  await expect(publish).toBeEnabled();
  await publish.click();
  await expect(card.getByText('Zverejnené', { exact: true })).toBeVisible();
  expect((await clip.published('instagram'))[0].size).toBe(statSync(clip.video).size);
});
