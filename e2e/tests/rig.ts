import { copyFileSync, mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { type Locator, type Page, expect, test as base } from '@playwright/test';

export { expect };

const fake = process.env.E2E_FAKE!;
export const withoutAccounts = process.env.E2E_WITHOUT_ACCOUNTS!;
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

  /** What is out of this clip on the fake services. */
  async published(service: Service): Promise<{ title: string; text: string; size: number }[]> {
    const all = await (await this.page.request.get(`${fake}/fake/published`)).json();
    // TikTok gets no text, so all of its videos look the same: its tests compare numbers.
    return all.filter(
      (p: { service: string; text: string }) =>
        p.service === service && (service === 'tiktok' || p.text.includes(this.slug)),
    );
  }

  async behave(service: Service, mode: string): Promise<void> {
    const answer = await this.page.request.post(`${fake}/fake/${service}/${mode}`);
    expect(answer.ok()).toBe(true);
  }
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
    for (const service of SERVICES) await clip.behave(service, 'good');
    await use(clip);
  },
});
