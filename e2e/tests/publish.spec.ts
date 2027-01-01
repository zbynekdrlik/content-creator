import { readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { SERVICES, expect, fits, test } from './rig';

const size = () => statSync(join(process.env.E2E_FOLDER!, 'test.mp4')).size;

for (const [service, link] of [
  ['youtube', /^https:\/\/www\.youtube\.com\/shorts\//],
  ['instagram', /^https:\/\/www\.instagram\.com\/reel\//],
  ['facebook', /^https:\/\/www\.facebook\.com\/reel\//],
  ['facebook2', /^https:\/\/www\.facebook\.com\/reel\//],
  ['tiktok', /^https:\/\/www\.tiktok\.com\//],
] as const) {
  test(`a press publishes on ${service} exactly once`, async ({ page, clip }) => {
    await clip.behave(service, 'slow');
    const card = (await clip.open()).card(service);
    // The second click of a nervous finger comes to a key that is off.
    await card.getByRole('button', { name: 'Zverejniť' }).dblclick();
    await expect(card.getByText('Zverejňuje sa…')).toBeVisible();
    await expect(card.getByText('Zverejnené', { exact: true })).toBeVisible({ timeout: 15_000 });
    const open = card.getByRole('link', { name: /^Otvoriť na/ });
    await expect(open).toHaveAttribute('href', link);
    await expect(card.getByRole('button', { name: 'Zverejniť' })).toHaveCount(0);
    await expect(card.getByLabel('Popis')).not.toBeEditable();
    const out = await clip.published(service);
    expect(out).toEqual([
      expect.objectContaining({ text: `Popis ${clip.slug} #viera #nádej`, size: size() }),
    ]);
    // Nothing else went with it, not to the other page on Facebook either.
    for (const other of SERVICES) {
      if (other !== service) expect(await clip.published(other)).toHaveLength(0);
    }
    const other = clip.card(service === 'tiktok' ? 'instagram' : 'tiktok');
    await expect(other.getByText('Čaká na zverejnenie')).toBeVisible();

    await page.reload();
    await expect(card.getByText('Zverejnené', { exact: true })).toBeVisible();
  });
}

test('TikTok is told about pictures made by a model, and the card says so', async ({ clip }) => {
  const file = join(clip.folder, 'clip.json');
  const about = JSON.parse(readFileSync(file, 'utf8'));
  writeFileSync(file, JSON.stringify({ ...about, made_with_ai: true }));
  await clip.open();
  await expect(clip.card('youtube').getByText('umelou inteligenciou')).toHaveCount(0);
  const card = clip.card('tiktok');
  await expect(card.getByText('TikTok pri videu ukáže, že obsahuje obrázky vytvorené umelou inteligenciou.')).toBeVisible();
  await card.getByRole('button', { name: 'Zverejniť' }).click();
  await expect(card.getByText('Zverejnené', { exact: true })).toBeVisible();
  // The fake keeps the mark in the title, which TikTok has none of.
  expect((await clip.published('tiktok')).map((video) => video.title)).toEqual(['AI']);
});

test('a clip that was put out by hand is marked and does not go out again', async ({ page, clip }) => {
  const card = (await clip.open()).card('tiktok');
  await card.getByRole('button', { name: 'Už je tam zverejnené' }).click();
  await expect(card.getByText('Zverejnené', { exact: true })).toBeVisible();
  await expect(card.getByText('Že je video zverejnené, potvrdil človek, nie služba.')).toBeVisible();
  for (const name of ['Zverejniť', 'Naplánovať', 'Už je tam zverejnené']) {
    await expect(card.getByRole('button', { name, exact: true })).toHaveCount(0);
  }
  await fits(page);
  expect(await clip.published('tiktok')).toHaveLength(0);
  await expect(clip.card('youtube').getByRole('button', { name: 'Zverejniť' })).toBeEnabled();
  await card.getByRole('button', { name: 'To bol omyl' }).click();
  await card.getByRole('button', { name: 'Video tam nie je' }).click();
  await expect(card.getByRole('button', { name: 'Zverejniť' })).toBeEnabled();
});

test('a second press is refused, also from another window', async ({ page, clip, context }) => {
  await clip.behave('youtube', 'slow');
  const card = (await clip.open()).card('youtube');
  const seen = {
    title: await card.getByLabel('Názov').inputValue(),
    text: await card.getByLabel('Popis').inputValue(),
  };
  const fingerprint = await clip.watched();
  const other = await context.newPage();
  await other.goto(`/#/${clip.slug}`);
  await expect(clip.card('youtube', other).getByRole('button', { name: 'Zverejniť' })).toBeEnabled();

  await card.getByRole('button', { name: 'Zverejniť' }).click();
  // The other window hears of it with nobody touching it.
  await expect(clip.card('youtube', other).getByText('Zverejňuje sa…')).toBeVisible();
  await expect(clip.card('youtube', other).getByRole('button', { name: 'Zverejniť' })).toHaveCount(0);
  // And a window that did not hear is refused by the server.
  const press = () => page.request.post(`/api/clips/${clip.slug}/youtube/publish`, { data: { seen, fingerprint, seen_note: 0 } });
  const during = await press();
  expect([during.status(), await during.json()]).toEqual([409, { why: 'state', what: 'alreadypublishing' }]);
  await expect(card.getByText('Zverejnené', { exact: true })).toBeVisible({ timeout: 15_000 });
  const after = await press();
  expect([after.status(), await after.json()]).toEqual([409, { why: 'state', what: 'alreadypublished' }]);
  expect(await clip.published('youtube')).toHaveLength(1);
});

test('an unknown result is shown as such, and a person decides', async ({ page, clip }) => {
  await clip.behave('youtube', 'lost');
  const card = (await clip.open()).card('youtube');
  await card.getByRole('button', { name: 'Zverejniť' }).click();
  await expect(card.getByText('Treba skontrolovať')).toBeVisible({ timeout: 15_000 });
  await expect(card.getByText('Nevieme, či sa video zverejnilo.')).toBeVisible();
  await expect(card.getByRole('button', { name: 'Zverejniť' })).toHaveCount(0);

  await page.reload();
  await expect(card.getByText('Treba skontrolovať')).toBeVisible();
  await card.getByRole('button', { name: 'Video tam je', exact: true }).click();
  await expect(card.getByText('Zverejnené', { exact: true })).toBeVisible();
  // A mistake can be taken back, and said again.
  await card.getByRole('button', { name: 'To bol omyl' }).click();
  await expect(card.getByText('Treba skontrolovať')).toBeVisible();
  await card.getByRole('button', { name: 'Video tam je', exact: true }).click();
  await expect(card.getByText('Zverejnené', { exact: true })).toBeVisible();
  expect(await clip.published('youtube')).toHaveLength(1);
});

for (const service of ['instagram', 'facebook'] as const) test(`when it is not on ${service}, it can be published after all`, async ({ clip }) => {
  await clip.behave(service, 'lost');
  const card = (await clip.open()).card(service);
  await card.getByRole('button', { name: 'Zverejniť' }).click();
  const missing = card.getByRole('button', { name: 'Video tam nie je' });
  await expect(missing).toBeDisabled({ timeout: 15_000 });
  await expect(card.getByText(/sa dá potvrdiť od \d+:\d\d\./)).toBeVisible();
  await expect(missing).toBeEnabled({ timeout: 10_000 });
  await expect(card.getByText(/sa dá potvrdiť od/)).toBeHidden();
  await missing.click();
  await expect(card.getByText('Čaká na zverejnenie')).toBeVisible();
  await expect(card.getByRole('button', { name: 'Zverejniť' })).toBeEnabled();
});

for (const service of ['instagram', 'facebook'] as const) test(`a refusal of ${service} says that nothing is out, and it can be tried again`, async ({ clip }) => {
  await clip.behave(service, 'refuse');
  const card = (await clip.open()).card(service);
  await card.getByRole('button', { name: 'Zverejniť' }).click();
  await expect(card.getByText('Nepodarilo sa')).toBeVisible();
  await expect(card.getByText('Nič sa nezverejnilo.')).toBeVisible();
  await expect(card.getByText('Služba video odmietla.')).toBeVisible();
  expect(await clip.published(service)).toHaveLength(0);
  await clip.behave(service, 'good');
  await card.getByRole('button', { name: 'Zverejniť' }).click();
  await expect(card.getByText('Zverejnené', { exact: true })).toBeVisible();
  expect(await clip.published(service)).toHaveLength(1);
});

test('the service is asked before a person may publish again', async ({ clip }) => {
  await clip.behave('instagram', 'error-and-lost');
  const card = (await clip.open()).card('instagram');
  await card.getByRole('button', { name: 'Zverejniť' }).click();
  const missing = card.getByRole('button', { name: 'Video tam nie je' });
  await expect(missing).toBeEnabled({ timeout: 20_000 });
  // By now Instagram knows, and the person has looked too quickly.
  await clip.behave('instagram', 'good');
  await missing.click();
  await expect(card.getByText('Zverejnené', { exact: true })).toBeVisible();
  expect(await clip.published('instagram')).toHaveLength(1);
});

test('a clip whose folder is gone can still be decided', async ({ page, clip }) => {
  await clip.behave('youtube', 'lost');
  const card = (await clip.open()).card('youtube');
  await card.getByRole('button', { name: 'Zverejniť' }).click();
  await expect(card.getByText('Treba skontrolovať')).toBeVisible({ timeout: 15_000 });
  await page.goto('about:blank');
  rmSync(clip.folder, { recursive: true });

  await page.goto('/');
  // Its title was in the folder too.
  await page.getByRole('link', { name: clip.slug }).click();
  await expect(page.getByText('Priečinok s klipom už na serveri nie je. Treba ešte rozhodnúť')).toBeVisible();
  await expect(page.getByRole('region')).toHaveCount(1);
  await card.getByRole('button', { name: 'Video tam je', exact: true }).click();
  await expect(card.getByText('Zverejnené', { exact: true })).toBeVisible();
  await expect(page.getByText('Treba ešte rozhodnúť')).toBeHidden();
  // A mistake can be taken back here too.
  await card.getByRole('button', { name: 'To bol omyl' }).click();
  await expect(card.getByText('Treba skontrolovať')).toBeVisible();
});

test('when the service does not answer, the person is told and decides', async ({ page, clip, allow }) => {
  await clip.behave('youtube', 'lost');
  const card = (await clip.open()).card('youtube');
  await card.getByRole('button', { name: 'Zverejniť' }).click();
  const missing = card.getByRole('button', { name: 'Video tam nie je' });
  await expect(missing).toBeEnabled({ timeout: 20_000 });
  allow(/status of 409/);
  await missing.click();
  await expect(card.getByText('Služba nám neodpovedala, či tam video je.')).toBeVisible({ timeout: 15_000 });
  await expect(card.getByText('Treba skontrolovať')).toBeVisible();
  await expect(missing).toBeEnabled();
  await missing.click();
  await expect(card.getByText('Čaká na zverejnenie')).toBeVisible();
  await page.reload();
  await expect(card.getByRole('button', { name: 'Zverejniť' })).toBeEnabled();
});

test('an answer that takes long reaches the page by itself', async ({ clip, allow }) => {
  await clip.behave('youtube', 'whole-and-lost');
  const card = (await clip.open()).card('youtube');
  await card.getByRole('button', { name: 'Zverejniť' }).click();
  const missing = card.getByRole('button', { name: 'Video tam nie je' });
  await expect(missing).toBeEnabled({ timeout: 20_000 });
  await clip.behave('youtube', 'slow-look');
  allow(/status of 409/);
  await missing.click();
  const waits = card.getByText(/Služba (ešte )?neodpoved/);
  await expect(waits).toBeVisible({ timeout: 15_000 });
  await expect(card.getByText('Služba odpovedala, ale nevie, či tam video je.')).toBeVisible({ timeout: 15_000 });
  await expect(waits).toBeHidden();
  await missing.click();
  await expect(card.getByText('Čaká na zverejnenie')).toBeVisible();
});

test('nobody says that a video is missing while TikTok still works on it', async ({ page, clip, allow }) => {
  await clip.behave('tiktok', 'error-and-lost');
  const card = (await clip.open()).card('tiktok');
  await card.getByRole('button', { name: 'Zverejniť' }).click();
  const missing = card.getByRole('button', { name: 'Video tam nie je' });
  await expect(missing).toBeEnabled({ timeout: 20_000 });
  allow(/status of 422/);
  await missing.click();
  await expect(card.getByText('Služba video ešte spracúva. Niekedy to trvá aj vyše hodiny.')).toBeVisible({ timeout: 15_000 });
  await expect(missing).toBeDisabled();
  await expect(card.getByText('Pozrite sa na účet')).toHaveCount(0);
  await expect(card.getByText('Treba skontrolovať')).toBeVisible();
  await fits(page);
  await card.getByRole('button', { name: 'Video tam je' }).click();
  await expect(card.getByText('Zverejnené', { exact: true })).toBeVisible();
});
