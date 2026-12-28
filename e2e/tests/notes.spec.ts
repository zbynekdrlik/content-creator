import { copyFileSync, renameSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { expect, test } from './rig';

const QUESTION = 'K videu je otvorená pripomienka. Naozaj zverejniť túto verziu?';

test('a note goes to the session, and its state and answer come back by themselves', async ({ page, clip }) => {
  const { notes } = await clip.open();
  const send = notes.getByRole('button', { name: 'Poslať pripomienku' });
  await expect(send).toBeDisabled();
  const player = page.locator('video.player');
  await expect.poll(() => player.evaluate((v: HTMLVideoElement) => v.readyState)).toBeGreaterThan(0);
  await player.evaluate((v: HTMLVideoElement) => { v.currentTime = 2.4; });
  await notes.getByRole('button', { name: 'Pridať čas z videa (0:02)' }).click();
  // The video goes on, and the time that was taken stays.
  await player.evaluate((v: HTMLVideoElement) => { v.currentTime = 1; });
  await expect(notes.getByText('Čas vo videu: 0:02')).toBeVisible();
  const text = 'Menšie titulky\n<b>prosím</b>';
  await notes.getByLabel('Čo treba zmeniť?').fill(text);
  await send.click();

  const line = notes.getByRole('listitem');
  await expect(line).toHaveCount(1);
  await expect(line.getByText('Odoslané', { exact: true })).toBeVisible();
  // It is shown as it was written, and nothing in it is a part of the page.
  await expect(line.getByText('<b>prosím</b>')).toBeVisible();
  await expect(line).toContainText('Čas vo videu: 0:02');
  await expect(line).toContainText('Manažérka');
  await expect(notes.getByLabel('Čo treba zmeniť?')).toHaveValue('');
  expect(clip.openNotes()).toEqual([
    expect.objectContaining({ text, seconds: 2, state: 'sent', fingerprint: await clip.watched() }),
  ]);

  clip.take();
  await expect(line.getByText('Pracuje sa na tom')).toBeVisible();
  // The session puts a new video there and answers.
  const fresh = join(clip.folder, 'fresh');
  copyFileSync(clip.video, fresh);
  writeFileSync(fresh, 'free', { flag: 'a' });
  renameSync(fresh, clip.video);
  clip.answer('Titulky sú menšie.');
  await expect(line.getByText('Hotové', { exact: true })).toBeVisible();
  await expect(line.getByText('Titulky sú menšie.')).toBeVisible();
  await expect(line.getByText('Odvtedy pribudla nová verzia videa.')).toBeVisible();
  await expect(page.getByRole('button', { name: 'Prehrať nové video' })).toBeVisible();
  expect(clip.openNotes()).toEqual([]);
});

test('the list shows how it stands with the notes', async ({ page, clip }) => {
  await clip.open();
  await clip.note('Iná hudba');
  await page.getByRole('link', { name: 'Všetky klipy' }).click();
  const line = page.getByRole('link', { name: clip.title });
  await expect(line).toContainText('PripomienkyOdoslané');
  clip.take();
  await expect(line).toContainText('PripomienkyPracuje sa na tom');
  clip.answer('Hudba je iná.');
  await expect(line).toContainText('PripomienkyHotové');
});

test('a double press sends a note once', async ({ page, clip }) => {
  const { notes } = await clip.open();
  await page.route('**/notes', async (route) => {
    await new Promise((over) => setTimeout(over, 500));
    await route.continue();
  });
  await notes.getByLabel('Čo treba zmeniť?').fill('Raz');
  await notes.getByRole('button', { name: 'Poslať pripomienku' }).dblclick();
  await expect(notes.getByRole('button', { name: 'Odosiela sa…' })).toBeDisabled();
  await expect(notes.getByRole('listitem')).toHaveCount(1);
  await expect(notes.getByLabel('Čo treba zmeniť?')).toHaveValue('');
  expect(clip.openNotes()).toHaveLength(1);
});

test('without a connection the note stays in the box, also after a reload', async ({ page, clip, allow }) => {
  const { notes } = await clip.open();
  const box = notes.getByLabel('Čo treba zmeniť?');
  allow(/ERR_INTERNET_DISCONNECTED|ERR_FAILED/);
  await page.route('**/notes', (route) => route.abort('internetdisconnected'));
  await box.fill('Nestratí sa');
  await notes.getByRole('button', { name: 'Poslať pripomienku' }).click();
  await expect(notes.getByRole('alert')).toContainText('Pripomienku sa nepodarilo odoslať. Text ostal v políčku');
  await expect(box).toHaveValue('Nestratí sa');
  expect(clip.openNotes()).toEqual([]);

  await page.reload();
  await expect(box).toHaveValue('Nestratí sa');
  await page.unroute('**/notes');
  await notes.getByRole('button', { name: 'Poslať pripomienku' }).click();
  await expect(notes.getByRole('listitem')).toHaveCount(1);
  await expect(box).toHaveValue('');
  expect(clip.openNotes()).toHaveLength(1);
  // What was sent does not come back.
  await page.reload();
  await expect(notes.getByRole('listitem')).toHaveCount(1);
  await expect(box).toHaveValue('');
});

test('a note whose answer got lost is not stored twice by a second press', async ({ page, clip, allow }) => {
  const { notes } = await clip.open();
  const box = notes.getByLabel('Čo treba zmeniť?');
  allow(/ERR_FAILED/);
  // The page cannot find out by itself either.
  await page.route('**/api/clips', (route) => route.abort());
  await page.route('**/notes', async (route) => {
    await route.fetch();
    await route.abort();
  });
  await box.fill('Len raz');
  const send = notes.getByRole('button', { name: 'Poslať pripomienku' });
  await send.click();
  await expect(notes.getByRole('alert')).toBeVisible();
  expect(clip.openNotes()).toHaveLength(1);
  await expect(box).toHaveValue('Len raz');

  await page.unroute('**/notes');
  await send.click();
  await expect(notes.getByRole('listitem')).toHaveCount(1);
  await expect(box).toHaveValue('');
  await expect(notes.getByRole('alert')).toHaveCount(0);
  expect(clip.openNotes()).toHaveLength(1);
});

test('a connection that only hangs is given up, and the text stays', async ({ page, clip }) => {
  await page.clock.install();
  const { notes } = await clip.open();
  await page.route('**/notes', () => {});
  await notes.getByLabel('Čo treba zmeniť?').fill('Čaká');
  await notes.getByRole('button', { name: 'Poslať pripomienku' }).click();
  await expect(notes.getByRole('button', { name: 'Odosiela sa…' })).toBeDisabled();
  await page.clock.fastForward(20_000);
  await expect(notes.getByRole('alert')).toContainText('Text ostal v políčku');
  await expect(notes.getByLabel('Čo treba zmeniť?')).toHaveValue('Čaká');
  await expect(notes.getByRole('button', { name: 'Poslať pripomienku' })).toBeEnabled();
});

test('when only the answer got lost, the page finds the note and empties the box', async ({ page, clip, allow }) => {
  const { notes } = await clip.open();
  allow(/ERR_FAILED/);
  await page.route('**/notes', async (route) => {
    await route.fetch();
    await route.abort();
  });
  await notes.getByLabel('Čo treba zmeniť?').fill('Prišla');
  await notes.getByRole('button', { name: 'Poslať pripomienku' }).click();
  await expect(notes.getByRole('listitem')).toHaveCount(1);
  await expect(notes.getByLabel('Čo treba zmeniť?')).toHaveValue('');
});

test('a note that has arrived is not called lost when the answer fails later', async ({ page, clip, allow }) => {
  const { notes } = await clip.open();
  allow(/ERR_FAILED/);
  let fail = () => {};
  const failed = new Promise<void>((over) => (fail = over));
  await page.route('**/notes', async (route) => {
    await route.fetch();
    await failed;
    await route.abort();
  });
  await notes.getByLabel('Čo treba zmeniť?').fill('Prišla');
  await notes.getByRole('button', { name: 'Poslať pripomienku' }).click();
  await expect(notes.getByRole('listitem')).toHaveCount(1);
  await expect(notes.getByLabel('Čo treba zmeniť?')).toHaveValue('');
  fail();
  await expect(notes.getByRole('button', { name: 'Poslať pripomienku' })).toBeVisible();
  await expect(notes.getByRole('alert')).toHaveCount(0);
});

test('a late answer does not put an older state back', async ({ page, clip }) => {
  const { notes } = await clip.open();
  let go = () => {};
  const late = new Promise<void>((over) => (go = over));
  await page.route('**/notes', async (route) => {
    const response = await route.fetch();
    await late;
    await route.fulfill({ response });
  });
  await notes.getByLabel('Čo treba zmeniť?').fill('Rýchlo');
  await notes.getByRole('button', { name: 'Poslať pripomienku' }).click();
  await expect(notes.getByText('Odoslané')).toBeVisible();
  clip.take();
  await expect(notes.getByText('Pracuje sa na tom')).toBeVisible();
  go();
  await expect(notes.getByRole('button', { name: 'Poslať pripomienku' })).toBeVisible();
  await expect(notes.getByText('Pracuje sa na tom')).toBeVisible();
});

test('while a note is open, publishing asks once more', async ({ page, clip }) => {
  await clip.open();
  await clip.note('Ešte nie');
  const card = clip.card('youtube');
  const publish = card.getByRole('button', { name: 'Zverejniť', exact: true });
  // Two quick clicks are still no yes.
  await publish.dblclick();
  await expect(card.getByText(QUESTION)).toBeVisible();
  await expect(publish).toBeDisabled();
  await card.getByRole('button', { name: 'Nie, počkať' }).click();
  await expect(card.getByText(QUESTION)).toBeHidden();
  await expect(card.getByText('Čaká na zverejnenie')).toBeVisible();

  // The answer comes while the page asks, so there is nothing to ask about.
  await publish.click();
  await expect(card.getByText(QUESTION)).toBeVisible();
  clip.answer('Hotovo.');
  await expect(card.getByText(QUESTION)).toBeHidden();
  await expect(publish).toBeEnabled();
  expect(await clip.published('youtube')).toHaveLength(0);

  await clip.note('Predsa len niečo');
  clip.take();
  await expect(clip.notes.getByText('Pracuje sa na tom')).toBeVisible();
  await publish.click();
  await card.getByRole('button', { name: 'Áno, zverejniť' }).click();
  await expect(card.getByText('Zverejnené', { exact: true })).toBeVisible();
  expect(await clip.published('youtube')).toHaveLength(1);
  await page.reload();
  await expect(clip.notes.getByRole('listitem')).toHaveCount(2);
});

test('nothing is wider than the screen with a long note', async ({ page, clip }) => {
  await clip.open();
  await clip.note(`https://example.org/${'a'.repeat(300)}`);
  clip.answer('b'.repeat(300));
  await expect(clip.notes.getByText('Hotové', { exact: true })).toBeVisible();
  const over = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
  expect(over).toBeLessThanOrEqual(0);
});
