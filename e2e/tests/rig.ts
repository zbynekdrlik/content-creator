import { execFileSync } from 'node:child_process';
import { copyFileSync, mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { type Locator, type Page, expect, test as base } from '@playwright/test';

export { expect };

const fake = process.env.E2E_FAKE!;
export const withoutAccounts = process.env.E2E_WITHOUT_ACCOUNTS!;
/** Here YouTube can be connected. */
export const toConnect = process.env.E2E_CONNECT!;
let number = 0;

/** Moves the clock by which the plans go out so many seconds from the real one. */
export const ahead = (seconds: number) => {
  const file = process.env.E2E_AHEAD!;
  // At once, or the server would read an empty file.
  writeFileSync(`${file}-new`, String(Math.round(seconds)));
  renameSync(`${file}-new`, file);
};

const toConnectAt = (name: string) => join(process.env.E2E_FOLDER!, 'accounts-to-connect', name);

/** A login to YouTube, usually the one that publishes; there the fake knows only `fake-refresh-0`. */
export const putLogin = (refresh: string, name = 'youtube') => {
  const { web } = JSON.parse(readFileSync(toConnectAt('youtube-client.json'), 'utf8'));
  writeFileSync(toConnectAt(`${name}.json`), JSON.stringify({ ...web, refresh_token: refresh }));
};

/** There nothing is connected any more. */
export const removeLogins = () => {
  for (const name of ['youtube', 'youtube-read', 'youtube-comments']) rmSync(toConnectAt(`${name}.json`), { force: true });
};

/** A day that is always ahead, as the field for a day wants it. */
export const tomorrow = () => new Intl.DateTimeFormat('sv-SE', { timeZone: 'Europe/Bratislava' }).format(Date.now() + 86_400_000);

export const SERVICES = ['instagram', 'facebook', 'facebook2', 'youtube', 'tiktok'] as const;
/** What else the fake plays. */
const OTHERS = ['google', 'youtube-read', 'youtube-comments'] as const;
type Service = (typeof SERVICES)[number];
const NAMES = { instagram: 'Instagram', facebook: 'Facebook', facebook2: 'Facebook – druhá stránka', youtube: 'YouTube Shorts', tiktok: 'TikTok' };

/** A clip that no other test knows, so each begins with a draft. */
export class Clip {
  readonly slug = `klip-${process.env.TEST_WORKER_INDEX}-${Date.now()}-${number++}`;
  readonly title = `Skúšobný klip ${this.slug}`;

  readonly folder = join(process.env.E2E_FOLDER!, 'clips', this.slug);
  readonly video = join(this.folder, 'clip.mp4');

  constructor(readonly page: Page) {
    const { folder } = this;
    mkdirSync(folder);
    const text = `Popis ${this.slug} #viera #nádej`;
    // The second page on Facebook begins with the text of the first.
    const texts = { instagram: { text }, facebook: { text }, youtube: { title: `Názov ${this.slug}`, text }, tiktok: { text } };
    writeFileSync(join(folder, 'clip.json'), JSON.stringify({ title: this.title, texts }));
    copyFileSync(join(process.env.E2E_FOLDER!, 'test.mp4'), this.video);
  }

  async open(): Promise<this> {
    await this.page.goto(`/#/${this.slug}`);
    await expect(this.page.getByRole('heading', { name: this.title })).toBeVisible();
    return this;
  }

  card(service: Service, page = this.page): Locator {
    return page.getByRole('region', { name: NAMES[service], exact: true });
  }

  /** The fingerprint of the video that the page plays. */
  async watched(): Promise<string | null> {
    const player = this.page.locator('video.player');
    await expect(player).toHaveAttribute('src', /v=/);
    return new URL(await player.evaluate((v: HTMLVideoElement) => v.src)).searchParams.get('v');
  }

  get notes(): Locator {
    return this.page.getByRole('region', { name: 'Pripomienky' });
  }

  /** Writes a note on the page and sends it. */
  async note(text: string): Promise<void> {
    await this.notes.getByLabel('Čo treba zmeniť?').fill(text);
    await this.notes.getByRole('button', { name: 'Poslať pripomienku' }).click();
    await expect(this.notes.getByRole('listitem').filter({ hasText: text })).toBeVisible();
  }

  /** What the session sees of this clip, by the command that it uses. */
  openNotes(): { id: number; text: string; state: string; seconds: number | null; fingerprint: string; plan: string | null }[] {
    return command('list').filter((note) => note.clip === this.slug);
  }

  take(): void {
    for (const note of this.openNotes()) command('take', String(note.id));
  }

  answer(text: string): void {
    const file = join(process.env.E2E_FOLDER!, 'answer.txt');
    writeFileSync(file, text);
    for (const note of this.openNotes()) command('answer', String(note.id), '--text-file', file);
  }

  /** What is out of this clip on the fake services. */
  async published(service: Service): Promise<{ title: string; text: string; size: number }[]> {
    const all = await (await this.page.request.get(`${fake}/fake/published`)).json();
    return all.filter(
      (p: { service: string; text: string }) =>
        p.service === service && p.text.includes(this.slug),
    );
  }

  /** What is out of our answers to the comments of this video. */
  async replies(video: string): Promise<{ parent: string; text: string }[]> {
    const all = await (await this.page.request.get(`${fake}/fake/replies`)).json();
    return all.filter((reply: { parent: string }) => reply.parent.endsWith(`-${video}`));
  }

  /** Publishes the clip on YouTube and says the id of the video. */
  async putOut(): Promise<string> {
    const card = this.card('youtube');
    await card.getByRole('button', { name: 'Zverejniť' }).click();
    const link = await card.getByRole('link', { name: 'Otvoriť na YouTube' }).getAttribute('href');
    return link!.split('/').pop()!;
  }

  async behave(service: Service | (typeof OTHERS)[number], mode: string): Promise<void> {
    const answer = await this.page.request.post(`${fake}/fake/${service}/${mode}`);
    expect(answer.ok()).toBe(true);
  }
}

/** Nothing is wider than the screen. */
export async function fits(page: Page) {
  const over = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
  expect(over).toBeLessThanOrEqual(0);
}

/** `cc-server notes`, as the session runs it. */
function command(...args: string[]) {
  const told = execFileSync('../target/debug/cc-server', ['notes', ...args], {
    env: { ...process.env, CC_DATA: process.env.E2E_DATA! },
    encoding: 'utf8',
  });
  return told.split('\n').filter(Boolean).map((line) => JSON.parse(line));
}

export const test = base.extend<{ clip: Clip; said: string[]; allow: (line: RegExp) => void }>({
  said: async ({}, use) => use([]),
  // A browser writes down every refusal of a server. Only a test that is about one allows it.
  allow: async ({ said }, use) => {
    const allowed: RegExp[] = [];
    await use((line) => allowed.push(line));
    const rest = said.filter((line) => !allowed.some((one) => one.test(line)));
    said.splice(0, said.length, ...rest);
  },
  // Every test ends with a clean console.
  page: async ({ page, said }, use) => {
    page.on('console', (message) => {
      if (['error', 'warning'].includes(message.type())) said.push(message.text());
    });
    page.on('pageerror', (error) => said.push(String(error)));
    await use(page);
    expect(said).toEqual([]);
  },
  clip: async ({ page }, use) => {
    const clip = new Clip(page);
    ahead(0);
    for (const service of [...SERVICES, ...OTHERS]) await clip.behave(service, 'good');
    await use(clip);
  },
});
