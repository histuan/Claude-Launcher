import { defineConfig } from '@playwright/test';

export default defineConfig({
  testDir: './app-tests',
  outputDir: './out/app-test-results',
  fullyParallel: false,
  workers: 1,
  forbidOnly: Boolean(process.env.CI),
  retries: 0,
  timeout: 60_000,
  reporter: [
    ['list'],
    ['json', { outputFile: 'out/app-test-results/report.json' }],
  ],
  expect: {
    timeout: 10_000,
  },
});
