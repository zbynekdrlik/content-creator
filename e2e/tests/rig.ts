import { execFileSync } from 'node:child_process';
import { copyFileSync, mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { type Locator, type Page, expect, test as base } from '@playwright/test';

export { expect };

const fake = process.env.E2E_FAKE!;
export const withoutAccounts = process.env.E2E_WITHOUT_ACCOUNTS!;
/** Here YouTube can be connected. */
export const toConnect = process.env.E2E_CONNECT!;
let number = 0;

export const SERVICES = ['instagram', 'facebook', 'youtube', 'tiktok'] as const;
type Service = (typeof SERVICES)[number];
const NAMES = { instagram: 'Instagram', facebook: 'Facebook', youtube: 'YouTube Shorts', tiktok: 'TikTok' };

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
  openNotes(): { id: number; text: string; state: string; seconds: number | null; fingerprint: string }[] {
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
    // TikTok gets no text, so all of its videos look the same: its tests compare numbers.
    return all.filter(
      (p: { service: string; text: string }) =>
        p.service === service && (service === 'tiktok' || p.text.includes(this.slug)),
    );
  }

  async behave(service: Service | 'google', mode: string): Promise<void> {
    const answer = await this.page.request.post(`${fake}/fake/${service}/${mode}`);
    expect(answer.ok()).toBe(true);
  }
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
    for (const service of [...SERVICES, 'google'] as const) await clip.behave(service, 'good');
    await use(clip);
  },
});
