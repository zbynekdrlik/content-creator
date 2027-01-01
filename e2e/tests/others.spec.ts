import { type Page } from '@playwright/test';
import { type Clip, expect, fits, test, tomorrow } from './rig';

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
  await card.getByLabel('Deň').fill(tomorrow());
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

/** The list comes only when the test lets it. */
async function hold(page: Page): Promise<() => void> {
  let let_go = () => {};
  const wait = new Promise<void>((done) => (let_go = done));
  await page.route('**/tiktok/others', async (route) => {
    await wait;
    await route.continue();
  });
  return let_go;
}

test('a note that comes while the list is read is not published over', async ({ page, clip }) => {
  await byHand(page, clip);
  const letGo = await hold(page);
  const card = clip.card('tiktok');
  await card.getByRole('button', { name: 'Zverejniť' }).click();
  await expect(card.getByText('Pozerám, čo už je na TikToku…')).toBeVisible();
  const note = { key: `k-${clip.slug}`, text: 'Toto ešte nezverejňujte', seconds: null, fingerprint: null };
  expect((await page.request.post(`/api/clips/${clip.slug}/notes`, { data: note })).ok()).toBe(true);
  await expect(clip.notes.getByText(note.text)).toBeVisible();
  letGo();
  await expect(card.getByText(/^Medzitým sa niečo zmenilo/)).toBeVisible();
  await expect(card.getByText(QUESTION)).toHaveCount(0);
  // The next press asks about the note first.
  await card.getByRole('button', { name: 'Zverejniť' }).click();
  await expect(card.getByText('K videu je otvorená pripomienka. Naozaj zverejniť túto verziu?')).toBeVisible();
  await card.getByRole('button', { name: 'Áno, zverejniť' }).click();
  await expect(card.getByText(QUESTION)).toBeVisible();
  expect(await clip.published('tiktok')).toHaveLength(0);
});

test('a text that is changed meanwhile ends the question', async ({ page, clip }) => {
  await byHand(page, clip);
  const card = clip.card('tiktok');
  await card.getByRole('button', { name: 'Zverejniť' }).click();
  await expect(card.getByText(QUESTION)).toBeVisible();
  // Somebody else saves another text.
  const text = `Iný text ${clip.slug}`;
  const seen = { title: '', text: await card.getByLabel('Popis').inputValue() };
  const saved = await page.request.put(`/api/clips/${clip.slug}/tiktok`, { data: { seen, text: { title: '', text } } });
  expect(saved.ok()).toBe(true);
  await expect(card.getByLabel('Popis')).toHaveValue(text);
  await expect(card.getByText(QUESTION)).toHaveCount(0);
  expect(await clip.published('tiktok')).toHaveLength(0);
});

test('a plan that is given up while the list is read is not made', async ({ page, clip }) => {
  await clip.open();
  const letGo = await hold(page);
  const card = clip.card('tiktok');
  await card.getByRole('button', { name: 'Naplánovať' }).click();
  await card.getByLabel('Deň').fill(tomorrow());
  await card.getByLabel('Čas na Slovensku').fill('19:00');
  await card.getByRole('button', { name: 'Potvrdiť plán' }).click();
  await card.getByRole('button', { name: 'Späť' }).click();
  letGo();
  await expect(card.getByRole('button', { name: 'Zverejniť' })).toBeEnabled();
  const told = await (await page.request.get(`/api/clips/${clip.slug}`)).json();
  expect(told.posts.map((post: { plan: unknown }) => post.plan)).toEqual([null, null, null, null, null]);
});

test('the last service stays chosen after the answer that TikTok has it', async ({ page, clip }) => {
  await byHand(page, clip);
  for (const service of ['facebook', 'facebook2', 'youtube'] as const) {
    await clip.card(service).getByRole('button', { name: 'Už je tam zverejnené' }).click();
    await expect(clip.card(service).getByText('Zverejnené', { exact: true })).toBeVisible();
  }
  const together = page.getByRole('region', { name: 'Zverejniť naraz', exact: true });
  await together.getByLabel('Instagram').check();
  await together.getByLabel('TikTok').check();
  await together.getByRole('button', { name: 'Zverejniť vybrané' }).click();
  await together.getByRole('button', { name: 'Áno, už tam je' }).click();
  await expect(together.getByLabel('TikTok')).toBeDisabled();
  await expect(together.getByLabel('Instagram')).toBeChecked();
  await together.getByRole('button', { name: 'Zverejniť vybrané' }).click();
  await expect(clip.card('instagram').getByText('Zverejnené', { exact: true })).toBeVisible({ timeout: 15_000 });
  expect(await clip.published('tiktok')).toHaveLength(0);
});

test('more at once: the ones that are not there go after the answer, also as a plan', async ({ page, clip }) => {
  await byHand(page, clip);
  const together = page.getByRole('region', { name: 'Zverejniť naraz', exact: true });
  await together.getByLabel('Instagram').check();
  await together.getByLabel('TikTok').check();
  await together.getByRole('button', { name: 'Naplánovať vybrané' }).click();
  await together.getByLabel('Deň').fill(tomorrow());
  await together.getByLabel('Čas na Slovensku').fill('19:00');
  await together.getByRole('button', { name: 'Potvrdiť plán' }).click();
  await together.getByRole('button', { name: 'Nie je tam, naplánovať' }).click();
  for (const service of ['instagram', 'tiktok'] as const) {
    await expect(clip.card(service).getByText('Naplánované', { exact: true })).toBeVisible();
    await clip.card(service).getByRole('button', { name: 'Zrušiť plán' }).click();
    await expect(clip.card(service).getByRole('button', { name: 'Zverejniť' })).toBeEnabled();
  }
  await together.getByLabel('Instagram').check();
  await together.getByLabel('TikTok').check();
  await together.getByRole('button', { name: 'Zverejniť vybrané' }).click();
  await together.getByRole('button', { name: 'Nie je tam, zverejniť' }).click();
  for (const service of ['instagram', 'tiktok'] as const) {
    await expect(clip.card(service).getByText('Zverejnené', { exact: true })).toBeVisible({ timeout: 15_000 });
    expect(await clip.published(service)).toHaveLength(1);
  }
});

test('a press whose answer comes late does not say that nothing was sent', async ({ page, clip }) => {
  await byHand(page, clip);
  let letGo = () => {};
  const wait = new Promise<void>((done) => (letGo = done));
  await page.route('**/tiktok/publish', async (route) => {
    const response = await route.fetch();
    await wait;
    await route.fulfill({ response });
  });
  const card = clip.card('tiktok');
  await card.getByRole('button', { name: 'Zverejniť' }).click();
  await card.getByRole('button', { name: 'Nie je tam, zverejniť' }).click();
  // The page learns it from the server before the answer to its own press.
  await expect(card.getByText('Zverejnené', { exact: true })).toBeVisible({ timeout: 15_000 });
  await expect(card.getByText(/^Medzitým sa niečo zmenilo/)).toHaveCount(0);
  letGo();
  await expect(card.getByRole('link', { name: 'Otvoriť na TikToku' })).toHaveCount(1);
  await expect(card.getByText(/^Medzitým sa niečo zmenilo/)).toHaveCount(0);
  expect(await clip.published('tiktok')).toHaveLength(1);
});

test('the time of a plan stays as it was confirmed while the list is read', async ({ page, clip }) => {
  await clip.open();
  const letGo = await hold(page);
  const card = clip.card('tiktok');
  await card.getByRole('button', { name: 'Naplánovať' }).click();
  await card.getByLabel('Deň').fill(tomorrow());
  await card.getByLabel('Čas na Slovensku').fill('19:00');
  await card.getByRole('button', { name: 'Potvrdiť plán' }).click();
  await expect(card.getByLabel('Čas na Slovensku')).toBeDisabled();
  await expect(card.getByLabel('Deň')).toBeDisabled();
  letGo();
  await expect(card.getByText(/^Vyjde\svo?\s.*19:00$/)).toBeVisible();
});

test('nobody can miss that a plan is not kept before the answer', async ({ page, clip }) => {
  const video = (number: number) => ({ text: `Staršie video číslo ${number} s popisom na dva riadky #viera`, at: '2026-11-05T18:31:25', link: `https://www.tiktok.com/@ucet/video/${number}`, picture: null });
  // The moment in which the new keys do nothing, long enough to be seen on a slow machine.
  await page.addInitScript(() => {
    const real = window.setTimeout;
    window.setTimeout = ((work: TimerHandler, after?: number, ...rest: unknown[]) => real(work, after === 700 ? 3000 : after, ...rest)) as typeof setTimeout;
  });
  await page.route('**/tiktok/others', (route) => route.fulfill({ json: Array.from({ length: 10 }, (_, number) => video(number)) }));
  await clip.open();
  const together = page.getByRole('region', { name: 'Zverejniť naraz', exact: true });
  await together.getByLabel('Instagram').check();
  await together.getByLabel('TikTok').check();
  await together.getByRole('button', { name: 'Naplánovať vybrané' }).click();
  await together.getByLabel('Deň').fill(tomorrow());
  await together.getByLabel('Čas na Slovensku').fill('19:00');
  await together.getByRole('button', { name: 'Potvrdiť plán' }).click();
  const yes = together.getByRole('button', { name: 'Nie je tam, naplánovať' });
  // The second click of a nervous finger answers nothing.
  await expect(yes).toBeDisabled();
  await expect(together.getByRole('button', { name: 'Späť' })).toBeDisabled();
  await expect(together.getByText('Plán ešte nie je uložený.')).toBeInViewport({ ratio: 1 });
  await expect(yes).toBeInViewport({ ratio: 1 });
  await fits(page);
  await yes.click();
  for (const service of ['instagram', 'tiktok'] as const) {
    const card = clip.card(service);
    await expect(card.getByText('Naplánované', { exact: true })).toBeVisible();
    await card.getByRole('button', { name: 'Zrušiť plán' }).click();
  }
  await expect(together.getByText('Plán ešte nie je uložený.')).toHaveCount(0);

  const card = clip.card('tiktok');
  await card.getByRole('button', { name: 'Zverejniť' }).click();
  await expect(card.getByText('Ešte sa nič nezverejnilo.')).toBeInViewport({ ratio: 1 });
  await expect(card.getByRole('button', { name: 'Nie je tam, zverejniť' })).toBeInViewport({ ratio: 1 });
});
