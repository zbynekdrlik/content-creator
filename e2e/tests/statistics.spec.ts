import type { Page } from '@playwright/test';
import { Clip, expect, fits, putLogin, removeLogins, test, toConnect } from './rig';

const numbers = (page: Page) => page.getByRole('region', { name: 'Štatistiky' });
const NB = '\u00a0';

test('a clip that is out shows its numbers by time and by day', async ({ page, clip }) => {
  await clip.open();
  await expect(numbers(page)).toHaveCount(0);
  await clip.putOut();
  const part = numbers(page);
  const tile = (name: string) => part.locator('.tile').filter({ hasText: name });
  await expect(part.getByText('Kanál na YouTube: Skúšobný kanál')).toBeVisible();
  // 28 days without the one that YouTube has left out.
  await expect(tile('Zobrazenia')).toContainText('540');
  await expect(tile('Zdieľania')).toContainText('27');
  await expect(tile('Čas pozerania')).toContainText(`2${NB}h${NB}15${NB}min`);
  await expect(part.locator('.day')).toHaveCount(28);

  await part.getByRole('button', { name: '7 dní' }).click();
  await expect(part.getByRole('button', { name: '7 dní' })).toHaveAttribute('aria-pressed', 'true');
  await expect(tile('Zobrazenia')).toContainText('120');
  await expect(part.locator('.day')).toHaveCount(7);
  // The zero is one that YouTube has given.
  await expect(tile('Komentáre')).toContainText('0');
  await expect(part.getByText(/Čísla sú za dni .* s oneskorením 2 až 3 dni/)).toBeVisible();

  await tile('Páči sa mi').click();
  await part.locator('.day').last().click();
  await expect(part.locator('.told')).toHaveText(/^\d+\.\u00a0\d+\.: 2$/);
  // Six days ago: the fourth of seven that end three days ago.
  await part.locator('.day').nth(3).click();
  await expect(part.locator('.told')).toContainText('YouTube číslo nedal');
  await part.getByText('Tabuľka po dňoch').click();
  await expect(part.getByRole('row')).toHaveCount(8);
  await expect(part.getByRole('cell', { name: '–' })).toHaveCount(1);

  await part.getByRole('button', { name: 'Celý čas' }).click();
  await expect(tile('Zobrazenia')).toContainText(`1${NB}204`);
  await expect(part.locator('.day')).toHaveCount(38);
  await fits(page);
});

test('what YouTube does not give is a dash', async ({ page, clip }) => {
  await clip.behave('youtube-read', 'off');
  await clip.open();
  await clip.putOut();
  const part = numbers(page);
  await part.getByRole('button', { name: 'Celý čas' }).click();
  await expect(part.locator('.tile').filter({ hasText: 'Páči sa mi' })).toContainText('–');
  await expect(part.getByText('Pomlčka znamená, že YouTube toto číslo nedal.')).toBeVisible();
});

test('a video that YouTube keeps private is not called published', async ({ page, clip }) => {
  await clip.behave('youtube-read', 'private');
  await clip.open();
  await clip.putOut();
  const card = clip.card('youtube');
  // The upload has said nothing about it; the reading of the numbers has.
  await expect(card.locator('.label')).toHaveText('Nahraté, nie je verejné');
  await expect(card.getByText('Treba ho ešte zverejniť v YouTube Studiu.')).toBeVisible();
  await fits(page);
  await page.getByRole('link', { name: 'Všetky klipy' }).click();
  const line = page.getByRole('listitem').filter({ hasText: clip.title });
  await expect(line.getByText('Nahraté, nie je verejné')).toBeVisible();
  await fits(page);
});

test('a video on another channel is told and is no zero', async ({ page, clip }) => {
  await clip.behave('youtube-read', 'other-channel');
  await clip.open();
  await clip.putOut();
  const words = 'Toto video je na kanáli Iný kanál, ale štatistiky čítame z kanála Skúšobný kanál.';
  await expect(numbers(page).getByText(words)).toBeVisible();
  await expect(numbers(page).locator('.tile')).toHaveCount(0);
  await page.goto('/#statistiky');
  await expect(page.getByRole('listitem').filter({ hasText: clip.title })).toContainText(words);
});

test('the overview compares the clips that are out', async ({ page, clip }) => {
  await clip.open();
  await clip.putOut();
  await page.getByRole('link', { name: 'Všetky klipy' }).click();
  await page.getByRole('link', { name: 'Štatistiky' }).click();
  await expect(page.getByRole('heading', { name: 'Štatistiky na YouTube' })).toBeVisible();
  const line = page.getByRole('listitem').filter({ hasText: clip.title });
  await expect(line.locator('.value')).toContainText('540');
  await expect(line.locator('.rest')).toContainText('Zdieľania: 27');
  await page.getByRole('button', { name: '7 dní' }).click();
  await page.getByRole('button', { name: 'Zdieľania' }).click();
  await expect(line.locator('.value')).toContainText('6');
  await expect(line.locator('.rest')).toContainText('Zobrazenia: 120');
  await fits(page);
  await line.getByRole('link', { name: clip.title }).click();
  await expect(page.getByRole('heading', { name: clip.title })).toBeVisible();
  // The phone's own key goes back to it.
  await page.goBack();
  await expect(page.getByRole('heading', { name: 'Štatistiky na YouTube' })).toBeVisible();
});

test.describe('on a page where nothing is connected yet', () => {
  test.beforeEach(() => {
    removeLogins();
    putLogin('fake-refresh-0');
  });
  test.afterEach(removeLogins);

  test('the numbers and the comments are connected, each by its own key', async ({ page, clip }) => {
    await page.goto(`${toConnect}/#/${clip.slug}`);
    await clip.putOut();
    const [stats, talk] = [numbers(page), page.getByRole('region', { name: 'Komentáre' })];
    await expect(stats.getByText('Štatistiky ešte nie sú pripojené.')).toBeVisible();
    await expect(stats.getByText('Dovoľujú iba čítať,')).toBeVisible();
    // Before the permission that could do more, the person is told so.
    await expect(talk.getByText('dovolilo videá aj mazať a meniť')).toBeVisible();
    await expect(talk.getByText('Náš program ním iba číta komentáre a posiela odpovede')).toBeVisible();
    await expect(talk.getByRole('link', { name: 'myaccount.google.com/connections' })).toHaveAttribute('href', 'https://myaccount.google.com/connections');
    await fits(page);

    let consent = page.waitForRequest(/\/google\/consent/);
    await stats.getByRole('button', { name: 'Pripojiť štatistiky' }).click();
    expect(new URL((await consent).url()).searchParams.get('scope')).toBe(
      'https://www.googleapis.com/auth/youtube.readonly https://www.googleapis.com/auth/yt-analytics.readonly',
    );
    await expect(page.getByText('Štatistiky sú pripojené.')).toBeVisible();
    await expect(page).toHaveURL(`${toConnect}/#/${clip.slug}`);
    await expect(stats.locator('.tile').first()).toContainText('540');

    consent = page.waitForRequest(/\/google\/consent/);
    await talk.getByRole('button', { name: 'Pripojiť komentáre' }).click();
    expect(new URL((await consent).url()).searchParams.get('scope')).toBe('https://www.googleapis.com/auth/youtube.force-ssl');
    await expect(page.getByText('Komentáre sú pripojené.')).toBeVisible();
    await expect(talk.getByText('Toto mi pomohlo.')).toBeVisible();
  });

  test('a login that was taken away is told with the day on which the numbers go', async ({ page, clip }) => {
    putLogin('fake-refresh-read', 'youtube-read');
    await page.goto(`${toConnect}/#/${clip.slug}`);
    await clip.putOut();
    await expect(numbers(page).locator('.tile').first()).toContainText('540');
    await expect(page.getByText(/sa .* zmažú/)).toHaveCount(0);

    await clip.behave('youtube-read', 'logged-out');
    const next = new Clip(page);
    await page.goto('about:blank');
    await page.goto(`${toConnect}/#/${next.slug}`);
    await next.putOut();
    const words = /Ak štatistiky znova nepripojíte, uložené denné čísla sa \d+\.\u00a0\d+\. zmažú\./;
    await expect(numbers(page).getByText(words)).toBeVisible();
    await expect(numbers(page).getByRole('button', { name: 'Pripojiť štatistiky' })).toBeEnabled();
    await fits(page);
    await page.goto(`${toConnect}/#statistiky`);
    await expect(page.getByText(words)).toBeVisible();

    await clip.behave('youtube-read', 'good');
    await page.getByRole('button', { name: 'Pripojiť štatistiky' }).click();
    await expect(page.getByText('Štatistiky sú pripojené.')).toBeVisible();
    await expect(page.getByText(words)).toHaveCount(0);
  });

  test('from the overview, and a login that may do more is not taken', async ({ page, clip }) => {
    await clip.behave('youtube-read', 'too-much');
    await page.goto(`${toConnect}/#statistiky`);
    await page.getByRole('button', { name: 'Pripojiť štatistiky' }).click();
    await expect(page.getByText('Štatistiky nie sú pripojené: povolenie by dovolilo viac, než treba')).toBeVisible();
    await expect(page).toHaveURL(`${toConnect}/#statistiky`);
    await fits(page);
    await clip.behave('youtube-read', 'quota');
    await page.getByRole('button', { name: 'Pripojiť štatistiky' }).click();
    await expect(page.getByText('Štatistiky sú pripojené.')).toBeVisible();
    await expect(page.getByText('Štatistiky budú znova po 9. hodine ráno.').first()).toBeVisible();
  });
});
