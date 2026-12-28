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

test('without an account the key is off', async ({ page, clip }) => {
  await page.goto(`${withoutAccounts}/#/${clip.slug}`);
  for (const service of SERVICES) {
    await expect(clip.card(service).getByText('Účet nie je pripojený.')).toBeVisible();
    await expect(clip.card(service).getByRole('button', { name: 'Zverejniť' })).toBeDisabled();
  }
});
