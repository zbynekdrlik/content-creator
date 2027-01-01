import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { defineConfig, devices } from '@playwright/test';

// Before this: `trunk build` in crates/cc-ui and `cargo build -p cc-server -p cc-fake`.
const PORT = Number(process.env.E2E_PORT ?? 18960);
const FAKE = PORT + 1;
const WITHOUT_ACCOUNTS = PORT + 2;
const CONNECT = PORT + 3;

// The workers read this file too, and have to find the same folder.
process.env.E2E_FOLDER ??= mkdtempSync(join(tmpdir(), 'content-creator-e2e-'));
const folder = process.env.E2E_FOLDER;
process.env.E2E_DATA = join(folder, `data-${PORT}`);
// How many seconds the clock of the plans is ahead; see `Clip.ahead`.
process.env.E2E_AHEAD = join(folder, 'ahead');
process.env.E2E_FAKE = `http://127.0.0.1:${FAKE}`;
process.env.E2E_WITHOUT_ACCOUNTS = `http://127.0.0.1:${WITHOUT_ACCOUNTS}`;
process.env.E2E_CONNECT = `http://127.0.0.1:${CONNECT}`;

if (process.env.TEST_WORKER_INDEX === undefined) {
  mkdirSync(join(folder, 'clips'), { recursive: true });
  // The application at Google that cc-fake knows, and no login yet.
  mkdirSync(join(folder, 'accounts-to-connect'), { recursive: true });
  writeFileSync(
    join(folder, 'accounts-to-connect', 'youtube-client.json'),
    JSON.stringify({ web: { client_id: 'fake-app', client_secret: 'fake-app-word' } }),
  );
  process.on('exit', () => rmSync(folder, { recursive: true, force: true }));
  // No recording of anybody. VP9, because the browser of the tests has no H.264.
  execFileSync('ffmpeg', [
    '-v', 'error', '-y',
    '-f', 'lavfi', '-i', 'testsrc2=size=360x640:rate=30:duration=4',
    '-f', 'lavfi', '-i', 'sine=frequency=440:duration=4',
    '-c:v', 'libvpx-vp9', '-deadline', 'realtime', '-cpu-used', '8', '-c:a', 'libopus',
    '-movflags', '+faststart', join(folder, 'test.mp4'),
  ]);
}

const bin = '../target/debug';
const server = (port: number, more: Record<string, string>) => ({
  command: `${bin}/cc-server`,
  url: `http://127.0.0.1:${port}/api/status`,
  reuseExistingServer: false,
  env: {
    CC_PORT: String(port),
    CC_LOCAL_DEV: 'Manažérka',
    CC_CLIPS: join(folder, 'clips'),
    CC_DATA: join(folder, `data-${port}`),
    CC_PAGE: '../crates/cc-ui/dist',
    // Every service at the fake; see `Settings::all_at`.
    CC_SERVICES_AT: `http://127.0.0.1:${FAKE}`,
    // All tests publish on the same few servers.
    CC_MOST_A_DAY: '1000',
    // The browser of the tests has no H.264.
    CC_ENCODER: '-c:v libvpx-vp9 -deadline realtime -cpu-used 8 -c:a libopus',
    ...more,
  },
});

export default defineConfig({
  testDir: 'tests',
  forbidOnly: true,
  // How the fake behaves is one setting for all.
  workers: 1,
  timeout: 30_000,
  use: { baseURL: `http://127.0.0.1:${PORT}`, trace: 'retain-on-failure', locale: 'sk-SK' },
  projects: [
    { name: 'phone', use: { ...devices['Pixel 7'] }, testIgnore: /news/ },
    { name: 'desktop', use: { ...devices['Desktop Chrome'] }, testIgnore: /news/ },
    // The browser of the two above is a smaller one, which refuses every notification.
    { name: 'news', use: { ...devices['Pixel 7'], channel: 'chromium' }, testMatch: /news/ },
  ],
  webServer: [
    {
      command: `${bin}/cc-fake ${FAKE} ${join(folder, 'accounts')}`,
      url: `http://127.0.0.1:${FAKE}/fake/published`,
      reuseExistingServer: false,
    },
    server(PORT, {
      CC_ACCOUNTS: join(folder, 'accounts'),
      CC_FACEBOOK_ENABLED: '1',
      CC_LOOK_AFTER_SECONDS: '4',
      CC_CLOCK_AHEAD: process.env.E2E_AHEAD,
      ...Object.fromEntries(
        ['instagram', 'facebook', 'facebook2', 'youtube', 'tiktok'].map((service) => [
          `CC_ADDRESS_${service.toUpperCase()}`,
          `https://example.org/@ucet-${service}`,
        ]),
      ),
    }),
    server(WITHOUT_ACCOUNTS, {}),
    server(CONNECT, {
      CC_ACCOUNTS: join(folder, 'accounts-to-connect'),
      CC_CLOCK_AHEAD: process.env.E2E_AHEAD,
      CC_ADDRESS: `http://127.0.0.1:${CONNECT}`,
      CC_ADDRESS_YOUTUBE: 'https://example.org/@ucet-youtube',
      CC_YOUTUBE_PRIVACY: 'private',
    }),
  ],
});
