import { defineConfig } from '@playwright/test';

export default defineConfig({
  testDir: './ui-tests',
  outputDir: './out/ui-test-results',
  snapshotPathTemplate: '{testDir}/snapshots/{arg}{ext}',
  fullyParallel: true,
  forbidOnly: Boolean(process.env.CI),
  retries: 0,
  timeout: 30_000,
  reporter: [
    ['list'],
    ['json', { outputFile: 'out/ui-test-results/report.json' }],
  ],
  use: {
    channel: 'msedge',
    headless: true,
    viewport: { width: 900, height: 600 },
    deviceScaleFactor: 1,
    locale: 'en-US',
    timezoneId: 'UTC',
    colorScheme: 'dark',
    reducedMotion: 'reduce',
    screenshot: 'off',
    trace: 'off',
    video: 'off',
  },
  expect: {
    timeout: 5_000,
    toHaveScreenshot: {
      animations: 'disabled',
      scale: 'css',
      maxDiffPixels: 0,
      threshold: 0.02,
    },
  },
});
