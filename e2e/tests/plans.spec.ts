import { copyFileSync, renameSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Locator } from '@playwright/test';
import { type Clip, ahead, expect, fits, putLogin, removeLogins, test, toConnect, withoutAccounts } from './rig';

const HOUR = 60 * 60;
const DAYS = ['v nedeľu', 'v pondelok', 'v utorok', 'v stredu', 'vo štvrtok', 'v piatok', 'v sobotu'];

/** At this moment every test here begins, for the browser and for the server: a noon in January, far
 * from the days on which the clocks change. */
const NOW = Date.UTC(2027, 0, 15, 11);
/** The clock of the server so many seconds after that moment. */
const setClock = (seconds: number) => ahead((NOW - Date.now()) / 1000 + seconds);

test.beforeEach(async ({ page, clip }) => {
  expect(clip).toBeTruthy();
  await page.clock.setFixedTime(NOW);
  setClock(0);
});

/** The whole minute in so many hours, as it is on the wall in Bratislava. */
function inHours(hours: number) {
  const at = new Date(NOW + hours * HOUR * 1000);
  const wall = (at: Date) => at.toLocaleString('sv-SE', { timeZone: 'Europe/Bratislava' }).split(' ');
  const [day, time] = wall(at);
  const [, month, date] = day.split('-').map(Number);
  const weekday = DAYS[new Date(`${day}T12:00:00Z`).getUTCDay()];
  const [hour, minute] = time.split(':');
  return {
    day,
    time: `${hour}:${minute}`,
    words: `${weekday} ${date}. ${month}. o ${Number(hour)}:${minute}`,
    /** Moves the clock of the server so many seconds after this moment. */
    pass: (seconds = 1) => setClock(hours * HOUR + seconds),
  };
}

type Time = ReturnType<typeof inHours>;

async function choose(card: Locator, at: Time) {
  await card.getByLabel('Deň').fill(at.day);
  await card.getByLabel('Čas na Slovensku').fill(at.time);
}

async function plan(card: Locator, at: Time) {
  await card.getByRole('button', { name: 'Naplánovať' }).click();
  await choose(card, at);
  await card.getByRole('button', { name: 'Potvrdiť plán' }).click();
  await expect(card.getByText('Naplánované', { exact: true })).toBeVisible();
}

const isPlanned = (card: Locator) => expect(card.getByText('Naplánované', { exact: true })).toBeVisible();
const isOut = (card: Locator) => expect(card.getByText('Zverejnené', { exact: true })).toBeVisible({ timeout: 15_000 });

function replaceVideo(clip: Clip) {
  const fresh = join(clip.folder, 'fresh');
  copyFileSync(clip.video, fresh);
  writeFileSync(fresh, 'free', { flag: 'a' });
  renameSync(fresh, clip.video);
}

test('a plan is confirmed as a whole sentence and goes out at its time', async ({ page, clip }) => {
  const at = inHours(3);
  const card = (await clip.open()).card('youtube');
  // The second click of a nervous finger confirms nothing.
  await card.getByRole('button', { name: 'Naplánovať' }).dblclick();
  await expect(card.getByRole('button', { name: 'Potvrdiť plán' })).toBeDisabled();
  await expect(card.getByRole('button', { name: 'Zverejniť' })).toBeDisabled();
  await choose(card, at);
  await expect(card.getByText(`Vyjde ${at.words}`)).toBeVisible();
  await expect(card.getByText('Vidieť ho bude o niekoľko minút neskôr')).toBeVisible();
  await fits(page);
  await card.getByRole('button', { name: 'Potvrdiť plán' }).dblclick();
  await isPlanned(card);
  await expect(card.getByText(`Vyjde ${at.words}`)).toBeVisible();
  await expect(card.getByText('Kto plánoval: Manažérka')).toBeVisible();
  await expect(card.getByLabel('Popis')).not.toBeEditable();
  await expect(card.getByRole('button', { name: 'Zverejniť' })).toHaveCount(0);
  await fits(page);

  await page.goto('/');
  const line = page.getByRole('link', { name: clip.title });
  await expect(line.getByText('Naplánované', { exact: true })).toBeVisible();
  await expect(line.getByText(`${at.words}, Manažérka`)).toBeVisible();
  await fits(page);
  expect(await clip.published('youtube')).toHaveLength(0);

  await line.click();
  await isPlanned(card);
  at.pass();
  // Nobody touches the page.
  await isOut(card);
  await expect(card.getByText(/^Plán bol na/)).toBeVisible();
  await expect(card.getByText('Začalo sa to neskôr')).toHaveCount(0);
  expect(await clip.published('youtube')).toEqual([expect.objectContaining({ title: `Názov ${clip.slug}` })]);
});

test('a plan is moved and cancelled', async ({ page, clip, context }) => {
  const [first, second] = [inHours(3), inHours(5)];
  const card = (await clip.open()).card('instagram');
  const other = await context.newPage();
  await other.goto(`/#/${clip.slug}`);
  const there = clip.card('instagram', other);
  await expect(there.getByRole('button', { name: 'Naplánovať' })).toBeEnabled();
  await plan(card, first);
  // The other window hears of it with nobody touching it.
  await isPlanned(there);

  await card.getByRole('button', { name: 'Zmeniť čas' }).click();
  await expect(card.getByLabel('Deň')).toHaveValue(first.day);
  await expect(card.getByLabel('Čas na Slovensku')).toHaveValue(first.time);
  await choose(card, second);
  await card.getByRole('button', { name: 'Potvrdiť nový čas' }).click();
  await expect(card.getByRole('button', { name: 'Potvrdiť nový čas' })).toHaveCount(0);
  await expect(there.getByText(`Vyjde ${second.words}`)).toBeVisible();
  first.pass();
  await page.waitForTimeout(500);
  expect(await clip.published('instagram')).toHaveLength(0);

  await there.getByRole('button', { name: 'Zrušiť plán' }).click();
  await expect(card.getByText('Čaká na zverejnenie')).toBeVisible();
  await expect(card.getByLabel('Popis')).toBeEditable();
  second.pass();
  await page.waitForTimeout(500);
  expect(await clip.published('instagram')).toHaveLength(0);
  await card.getByRole('button', { name: 'Zverejniť' }).click();
  await isOut(card);
});

test('a time that is over, or that there is not, is refused', async ({ page, clip, allow }) => {
  const card = (await clip.open()).card('youtube');
  await card.getByRole('button', { name: 'Naplánovať' }).click();
  await choose(card, inHours(-1));
  await expect(card.getByText('Tento čas už prešiel.')).toBeVisible();
  const confirm = card.getByRole('button', { name: 'Potvrdiť plán' });
  await expect(confirm).toBeDisabled();
  // Only the server knows when the clocks change.
  await card.getByLabel('Deň').fill('2027-03-28');
  await card.getByLabel('Čas na Slovensku').fill('02:30');
  allow(/status of 422/);
  await confirm.click();
  await expect(card.getByText('hodiny sa posúvajú dopredu')).toBeVisible();
  // What was chosen is still there to be mended.
  await card.getByLabel('Čas na Slovensku').fill('03:30');
  await confirm.click();
  await isPlanned(card);
  await card.getByRole('button', { name: 'Zrušiť plán' }).click();
  await expect(card.getByText('Čaká na zverejnenie')).toBeVisible();
  await page.reload();
  await expect(card.getByText('Čaká na zverejnenie')).toBeVisible();
});

test('an hour late it still goes out, and the page says so', async ({ clip }) => {
  const at = inHours(3);
  const card = (await clip.open()).card('youtube');
  await plan(card, at);
  at.pass(HOUR);
  await isOut(card);
  await expect(card.getByText('Začalo sa to neskôr')).toBeVisible();
  expect(await clip.published('youtube')).toHaveLength(1);
});

test('three hours late the person decides', async ({ page, clip }) => {
  const at = inHours(3);
  const card = (await clip.open()).card('youtube');
  await plan(card, at);
  at.pass(3 * HOUR);
  await expect(card.getByText('Plán nevyšiel', { exact: true })).toBeVisible();
  await expect(card.getByText('prešli viac ako 2 hodiny')).toBeVisible();
  expect(await clip.published('youtube')).toHaveLength(0);
  await fits(page);
  await page.goto('/');
  await expect(page.getByRole('link', { name: clip.title }).getByText('Plán nevyšiel')).toBeVisible();
  await clip.open();
  await card.getByRole('button', { name: 'Zverejniť' }).click();
  await isOut(card);
  await expect(card.getByText('prešli viac ako 2 hodiny')).toHaveCount(0);
});

test('a changed video does not go out, and can be planned anew', async ({ page, clip }) => {
  const at = inHours(3);
  const card = (await clip.open()).card('youtube');
  await plan(card, at);
  replaceVideo(clip);
  await page.reload();
  await expect(card.getByText('Podľa tohto plánu už nič nevyjde. Zrušte ho, pozrite si nové video')).toBeVisible();
  await expect(card.getByText(/^Vyjde/)).toHaveCount(0);
  await expect(card.getByRole('button', { name: 'Zmeniť čas' })).toHaveCount(0);
  await expect(card.getByRole('button', { name: 'Zrušiť plán' })).toBeVisible();
  await fits(page);
  at.pass();
  await expect(card.getByText('Plán nevyšiel', { exact: true })).toBeVisible();
  await expect(card.getByText('ale nič sa nezverejnilo. Video sa od naplánovania zmenilo.')).toBeVisible();
  expect(await clip.published('youtube')).toHaveLength(0);
  const again = inHours(5);
  await plan(card, again);
  again.pass();
  await isOut(card);
  expect(await clip.published('youtube')).toHaveLength(1);
});

test('while a plan waits, a press and a new text are refused by the server too', async ({ page, clip }) => {
  const card = (await clip.open()).card('youtube');
  const text = await card.getByLabel('Popis').inputValue();
  const seen = { title: await card.getByLabel('Názov').inputValue(), text };
  const fingerprint = await clip.watched();
  await plan(card, inHours(3));
  const at = `/api/clips/${clip.slug}/youtube`;
  const refused = [409, { why: 'state', what: 'planned' }];
  const press = await page.request.post(`${at}/publish`, { data: { seen, fingerprint, seen_note: 0 } });
  expect([press.status(), await press.json()]).toEqual(refused);
  const save = await page.request.put(at, { data: { seen, text: { ...seen, text: 'x' } } });
  expect([save.status(), await save.json()]).toEqual(refused);
  await card.getByRole('button', { name: 'Zrušiť plán' }).click();
  await expect(card.getByRole('button', { name: 'Zverejniť' })).toBeEnabled();
});

test('TikTok gets it into the app, and an open note is told', async ({ clip }) => {
  const at = inHours(3);
  const card = (await clip.open()).card('tiktok');
  await clip.note('Titulky sú malé');
  await card.getByRole('button', { name: 'Naplánovať' }).click();
  await choose(card, at);
  await expect(card.getByText(`Do aplikácie TikTok príde ${at.words}`)).toBeVisible();
  await card.getByRole('button', { name: 'Potvrdiť plán' }).click();
  await expect(card.getByText('K videu je otvorená pripomienka. Naozaj naplánovať túto verziu?')).toBeVisible();
  await card.getByRole('button', { name: 'Späť' }).click();
  await expect(card.getByLabel('Deň')).toHaveCount(0);
  await expect(card.getByRole('button', { name: 'Zverejniť' })).toBeEnabled();
});

test('a new note stops the plan until it is answered', async ({ page, clip }) => {
  const at = inHours(3);
  const card = (await clip.open()).card('youtube');
  await plan(card, at);
  await clip.note('Titulky sú malé');
  await expect(card.getByText('Po naplánovaní pribudla pripomienka')).toBeVisible();
  await expect(card.getByText('Preto nič nevyjde.')).toBeVisible();
  await expect(card.getByText(/^Vyjde/)).toHaveCount(0);
  await fits(page);
  // Whoever works on it knows how much time there is.
  expect(clip.openNotes()[0].plan).toBe('2027-01-15T14:00:00Z');
  await page.goto('/');
  const line = page.getByRole('link', { name: clip.title });
  await expect(line.getByText('Nič nevyjde. Po naplánovaní pribudla pripomienka')).toBeVisible();
  await expect(line.getByText('Plán stojí', { exact: true })).toBeVisible();
  await fits(page);
  await line.click();

  clip.take();
  clip.answer('Titulky ostávajú, aké boli.');
  await expect(card.getByText(`Vyjde ${at.words}`)).toBeVisible();
  await clip.note('Predsa len ich zväčšite');
  await expect(card.getByText(/^Vyjde/)).toHaveCount(0);
  at.pass();
  await expect(card.getByText('Plán nevyšiel', { exact: true })).toBeVisible();
  await expect(card.getByText('ale nič sa nezverejnilo. Po naplánovaní pribudla pripomienka')).toBeVisible();
  expect(await clip.published('youtube')).toHaveLength(0);

  // In spite of the note: the same question as before a press.
  const again = inHours(5);
  await card.getByRole('button', { name: 'Naplánovať' }).click();
  await choose(card, again);
  await card.getByRole('button', { name: 'Potvrdiť plán' }).dblclick();
  await expect(card.getByText('Naozaj naplánovať túto verziu?')).toBeVisible();
  await card.getByRole('button', { name: 'Nie, počkať' }).click();
  await expect(card.getByText('Naozaj naplánovať túto verziu?')).toHaveCount(0);
  await expect(card.getByText('Plán nevyšiel', { exact: true })).toBeVisible();
  await card.getByRole('button', { name: 'Potvrdiť plán' }).click();
  await card.getByRole('button', { name: 'Áno, naplánovať' }).click();
  await isPlanned(card);
  again.pass();
  await isOut(card);
  expect(await clip.published('youtube')).toHaveLength(1);
});

test('a page that is left open does not promise a time that has passed', async ({ page, clip }) => {
  const at = inHours(3);
  const card = (await clip.open()).card('youtube');
  await plan(card, at);
  // A server whose plans stand still tells nobody that something has changed.
  let asked = 0;
  await page.route('**/api/clips', async (route) => {
    const answer = await route.fetch();
    const told = await answer.json();
    const one = told.clips.find((one: { slug: string }) => one.slug === clip.slug);
    const waiting = one.posts.find((post: { service: string }) => post.service === 'youtube').plan;
    if (asked++) Object.assign(waiting, { stop: 'due', why: 'Naplánovaný čas už prešiel a klip ešte nevyšiel.', is_due: true, good_for: 0 });
    else waiting.good_for = 2;
    await route.fulfill({ response: answer, json: told });
  });
  await page.reload();
  await expect(card.getByText(`Vyjde ${at.words}`)).toBeVisible();
  await expect(card.getByText('Naplánovaný čas už prešiel a klip ešte nevyšiel. Skúšame to ďalej')).toBeVisible();
  await expect(card.getByText(/^Vyjde/)).toHaveCount(0);
  await page.unrouteAll({ behavior: 'wait' });
  await page.reload();
  await card.getByRole('button', { name: 'Zrušiť plán' }).click();
  await expect(card.getByText('Čaká na zverejnenie')).toBeVisible();
});

test('a service without a connection or done by hand is not planned', async ({ page, clip }) => {
  await page.goto(`${withoutAccounts}/#/${clip.slug}`);
  await expect(clip.card('youtube').getByRole('button', { name: 'Naplánovať' })).toBeDisabled();
  await expect(clip.card('facebook').getByText('Nahráva sa ručne', { exact: true })).toBeVisible();
  await expect(clip.card('facebook').getByRole('button', { name: 'Naplánovať' })).toHaveCount(0);
});

test('a plan says when the video will be private', async ({ page, clip }) => {
  putLogin('fake-refresh-0');
  try {
    await page.goto(`${toConnect}/#/${clip.slug}`);
    const card = clip.card('youtube');
    await plan(card, inHours(3));
    await expect(card.getByText('Video sa nahrá ako súkromné')).toBeVisible();
    await card.getByRole('button', { name: 'Zrušiť plán' }).click();
    await expect(card.getByText('Čaká na zverejnenie')).toBeVisible();
  } finally {
    removeLogins();
  }
});

/** The page hears of no change, as one whose connection has broken without a word. */
async function openOld(clip: Clip) {
  await clip.page.routeWebSocket('**/api/changes', () => {});
  return (await clip.open()).card('youtube');
}

/** Another person writes at another computer. */
async function otherNote(clip: Clip, text: string) {
  const data = { key: `other-${text.length}-${Date.now()}`, text, seconds: null, fingerprint: null };
  expect((await clip.page.request.post(`/api/clips/${clip.slug}/notes`, { data })).ok()).toBe(true);
}

const UNSEEN = 'Medzitým pribudla pripomienka. Prečítajte si ju a rozhodnite sa znova.';

test('a page left open does not publish over a note that it has not shown', async ({ clip, allow }) => {
  const card = await openOld(clip);
  await expect(card.getByRole('button', { name: 'Zverejniť' })).toBeEnabled();
  await otherNote(clip, 'Toto ešte nezverejňujte');
  allow(/status of 409/);
  await card.getByRole('button', { name: 'Zverejniť' }).click();
  await expect(card.getByText(UNSEEN)).toBeVisible();
  await expect(clip.notes.getByText('Toto ešte nezverejňujte')).toBeVisible();
  expect(await clip.published('youtube')).toHaveLength(0);
  await expect(card.getByText('Čaká na zverejnenie')).toBeVisible();
  // Now it is the usual question.
  await card.getByRole('button', { name: 'Zverejniť' }).click();
  await expect(card.getByText('Naozaj zverejniť túto verziu?')).toBeVisible();
  // While it stands there, one more note comes.
  await otherNote(clip, 'A ešte niečo');
  await card.getByRole('button', { name: 'Áno, zverejniť' }).click();
  await expect(card.getByText(UNSEEN)).toBeVisible();
  await expect(clip.notes.getByText('A ešte niečo')).toBeVisible();
  await expect(card.getByText('Naozaj zverejniť túto verziu?')).toHaveCount(0);
  await card.getByRole('button', { name: 'Zverejniť' }).click();
  await card.getByRole('button', { name: 'Áno, zverejniť' }).click();
  await expect.poll(async () => (await clip.published('youtube')).length).toBe(1);
  // This page hears nothing, so it is loaded anew.
  await clip.page.reload();
  await isOut(card);
  expect(await clip.published('youtube')).toHaveLength(1);
});

test('a page left open does not plan over a note that it has not shown', async ({ clip, allow }) => {
  const at = inHours(3);
  const card = await openOld(clip);
  await card.getByRole('button', { name: 'Naplánovať' }).click();
  await choose(card, at);
  await otherNote(clip, 'Toto ešte nezverejňujte');
  allow(/status of 409/);
  await card.getByRole('button', { name: 'Potvrdiť plán' }).click();
  await expect(card.getByText(UNSEEN)).toBeVisible();
  await expect(clip.notes.getByText('Toto ešte nezverejňujte')).toBeVisible();
  await expect(card.getByText('Čaká na zverejnenie')).toBeVisible();
  // The time is still chosen.
  await card.getByRole('button', { name: 'Potvrdiť plán' }).click();
  await expect(card.getByText('Naozaj naplánovať túto verziu?')).toBeVisible();
  await card.getByRole('button', { name: 'Áno, naplánovať' }).click();
  await isPlanned(card);
  await expect(card.getByText(`Vyjde ${at.words}`)).toBeVisible();

  // The same with another time; this plan is stopped by the newer note.
  await card.getByRole('button', { name: 'Zmeniť čas' }).click();
  await choose(card, inHours(5));
  await otherNote(clip, 'A ešte niečo');
  await card.getByRole('button', { name: 'Potvrdiť nový čas' }).click();
  await expect(card.getByText(UNSEEN)).toBeVisible();
  await expect(card.getByText('Preto nič nevyjde.')).toBeVisible();
  await card.getByRole('button', { name: 'Zrušiť plán' }).click();
  await expect(card.getByText('Čaká na zverejnenie')).toBeVisible();
  expect(await clip.published('youtube')).toHaveLength(0);
});
