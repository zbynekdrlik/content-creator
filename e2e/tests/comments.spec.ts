import type { Page } from '@playwright/test';
import { expect, fits, putLogin, removeLogins, test, toConnect } from './rig';

const talk = (page: Page) => page.getByRole('region', { name: 'Komentáre' });
const thread = (page: Page, who: string) => talk(page).locator('ul').first().locator(':scope > li').filter({ hasText: who });

test('comments are shown as text, with their answers and a link', async ({ page, clip }) => {
  await clip.open();
  const video = await clip.putOut();
  const second = thread(page, '@divak-dva');
  // Markup of a stranger is only letters.
  await expect(second.getByText('<b>Kde</b> nájdem <img src=x> celé video?')).toBeVisible();
  await expect(talk(page).locator('img, b')).toHaveCount(0);
  await expect(second.getByText('Je na kanáli 2.')).toBeVisible();
  await expect(second.getByRole('link', { name: 'Otvoriť na YouTube' }).first()).toHaveAttribute(
    'href',
    `https://www.youtube.com/watch?v=${video}&lc=Ug-two-${video}`,
  );
  await fits(page);
});

test('a person answers a comment, once', async ({ page, clip }) => {
  await clip.open();
  const video = await clip.putOut();
  const first = thread(page, '@divak-jeden');
  await first.getByRole('button', { name: 'Napísať odpoveď' }).click();
  await expect(first.getByText('Odpoveď uvidia všetci na YouTube pod menom Skúšobný kanál.')).toBeVisible();
  const press = first.getByRole('button', { name: 'Odpovedať' });
  await expect(press).toBeDisabled();
  await first.getByLabel('Vaša odpoveď').fill('  ');
  await expect(press).toBeDisabled();
  await first.getByLabel('Vaša odpoveď').fill('Ďakujeme!');
  await clip.behave('youtube-comments', 'slow');
  // A nervous finger, before the page could draw the key anew.
  await press.evaluate((key: HTMLButtonElement) => {
    key.click();
    key.click();
  });
  await expect(first.getByRole('button', { name: 'Odosiela sa…' })).toBeDisabled();
  await fits(page);
  await expect(first.getByText('Odpoveď je na YouTube.')).toBeVisible({ timeout: 15_000 });
  await clip.behave('youtube-comments', 'good');
  expect(await clip.replies(video)).toEqual([{ parent: `Ug-one-${video}`, text: 'Ďakujeme!' }]);
  // It is there now, under our name.
  await expect(first.getByRole('listitem').filter({ hasText: 'Ďakujeme!' }).getByText('My', { exact: true })).toBeVisible({ timeout: 15_000 });
});

test('an unknown result is told, and only a person sends it again', async ({ page, clip }) => {
  await clip.open();
  const video = await clip.putOut();
  const first = thread(page, '@divak-jeden');
  const write = async () => {
    await first.getByRole('button', { name: 'Napísať odpoveď' }).click();
    await first.getByLabel('Vaša odpoveď').fill('Vidíme sa v nedeľu.');
  };
  const isOpen = async () => {
    await expect(first.getByText('Nevieme, či odpoveď vyšla. Pozrite sa na YouTube pod tento komentár.')).toBeVisible();
    await expect(first.getByRole('button', { name: /^(Odpovedať|Napísať odpoveď)$/ })).toHaveCount(0);
  };
  await write();
  await clip.behave('youtube-comments', 'broken');
  await first.getByRole('button', { name: 'Odpovedať' }).click();
  await isOpen();
  await expect(first.getByLabel('Vaša odpoveď')).not.toBeEditable();
  // The text stays for another try, which ends the same way.
  await first.getByRole('button', { name: 'Nie je tam' }).click();
  await expect(first.getByLabel('Vaša odpoveď')).toHaveValue('Vidíme sa v nedeľu.');
  await first.getByRole('button', { name: 'Odpovedať' }).click();
  await isOpen();

  await clip.behave('youtube-comments', 'good');
  // Whoever loads the page anew has to decide too.
  await page.reload();
  await isOpen();
  expect(await clip.replies(video)).toEqual([]);
  await first.getByRole('button', { name: 'Nie je tam' }).click();
  await write();
  await first.getByRole('button', { name: 'Odpovedať' }).click();
  await expect(first.getByText('Odpoveď je na YouTube.')).toBeVisible();
  expect(await clip.replies(video)).toHaveLength(1);
});

test('that an answer is not there can be said only after ten minutes', async ({ page, clip, allow }) => {
  await page.clock.install();
  removeLogins();
  putLogin('fake-refresh-0');
  putLogin('fake-refresh-comments', 'youtube-comments');
  await page.goto(`${toConnect}/#/${clip.slug}`);
  await clip.putOut();
  const first = thread(page, '@divak-jeden');
  await first.getByRole('button', { name: 'Napísať odpoveď' }).click();
  await first.getByLabel('Vaša odpoveď').fill('Ďakujeme!');
  await clip.behave('youtube-comments', 'broken');
  await first.getByRole('button', { name: 'Odpovedať' }).click();
  await expect(first.getByText('Nevieme, či odpoveď vyšla.')).toBeVisible();
  await clip.behave('youtube-comments', 'good');
  const early = first.getByText(/YouTube ju môže zverejniť aj neskôr\. Že tam nie je, sa dá potvrdiť od \d+:\d\d\./);
  await expect(early).toBeVisible();
  await expect(first.getByRole('button', { name: 'Nie je tam' })).toHaveCount(0);
  await expect(first.getByRole('button', { name: 'Je tam' })).toBeEnabled();
  await fits(page);
  await page.reload();
  await expect(early).toBeVisible();
  // By itself, without loading the page anew.
  await page.clock.fastForward('11:00');
  await expect(early).toHaveCount(0);
  // The clock of the server has not moved, and that one counts.
  allow(/status of 422/);
  await first.getByRole('button', { name: 'Nie je tam' }).click();
  await expect(first.getByText('Ešte je skoro.')).toBeVisible();
  removeLogins();
});

test('an answer on its way is shown also after the page was loaded anew', async ({ page, clip }) => {
  await clip.open();
  const video = await clip.putOut();
  const first = thread(page, '@divak-jeden');
  await first.getByRole('button', { name: 'Napísať odpoveď' }).click();
  await first.getByLabel('Vaša odpoveď').fill('Ďakujeme!');
  await clip.behave('youtube-comments', 'slow-insert');
  await first.getByRole('button', { name: 'Odpovedať' }).click();
  await expect(first.getByRole('button', { name: 'Odosiela sa…' })).toBeVisible();
  await page.reload();
  await expect(first.getByText('Odpoveď sa ešte odosiela.')).toBeVisible();
  await expect(first.getByRole('button', { name: 'Napísať odpoveď' })).toHaveCount(0);
  await expect(first.getByRole('button', { name: 'Nie je tam' })).toHaveCount(0);
  // The page finds out by itself.
  await expect(first.getByRole('listitem').filter({ hasText: 'Ďakujeme!' })).toBeVisible({ timeout: 20_000 });
  await expect(first.getByRole('button', { name: 'Napísať odpoveď' })).toBeVisible();
  expect(await clip.replies(video)).toHaveLength(1);
});

test('a refusal says why, and the text stays', async ({ page, clip }) => {
  await clip.open();
  const video = await clip.putOut();
  const first = thread(page, '@divak-jeden');
  await first.getByRole('button', { name: 'Napísať odpoveď' }).click();
  await first.getByLabel('Vaša odpoveď').fill('Ďakujeme!');
  await clip.behave('youtube-comments', 'refuse');
  await first.getByRole('button', { name: 'Odpovedať' }).click();
  await expect(first.getByText('YouTube odpoveď odmietol.')).toBeVisible();
  await expect(first.getByLabel('Vaša odpoveď')).toHaveValue('Ďakujeme!');
  await expect(first.getByLabel('Vaša odpoveď')).toBeEditable();
  expect(await clip.replies(video)).toEqual([]);
});

for (const [mode, words] of [
  ['off', 'Komentáre sú pri tomto videu na YouTube vypnuté.'],
  ['quota', 'Komentáre znova ukáže po 9. hodine ráno.'],
  ['missing', 'Video je asi súkromné alebo zmazané.'],
  ['empty', 'Zatiaľ tu nie je žiadny zverejnený komentár.'],
  ['other-channel', 'Video nie je na pripojenom kanáli'],
]) {
  test(`without comments the reason is told: ${mode}`, async ({ page, clip }) => {
    await clip.behave('youtube-comments', mode);
    await clip.open();
    await clip.putOut();
    await expect(talk(page).getByText(words)).toBeVisible();
    await expect(talk(page).getByRole('button', { name: 'Napísať odpoveď' })).toHaveCount(0);
    // The numbers are there all the same.
    await expect(page.getByRole('region', { name: 'Štatistiky' }).locator('.tile')).toHaveCount(5);
  });
}
