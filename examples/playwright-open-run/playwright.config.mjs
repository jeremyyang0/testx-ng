import { defineConfig } from '@playwright/test';

const useTestX = Boolean(process.env.TESTX_API_URL && process.env.TESTX_RUN_TOKEN && process.env.TESTX_TASK_ID);
const blobDir = process.env.TESTX_SHARD_BLOB_DIR;

const reporters = [['list']];
if (blobDir) {
  reporters.push(['blob', { outputDir: blobDir }]);
}
if (useTestX) {
  reporters.push(['./testx-reporter.mjs']);
}

export default defineConfig({
  testDir: './tests',
  fullyParallel: false,
  workers: 1,
  retries: 0,
  timeout: 90_000,
  use: {
    headless: true,
    browserName: 'chromium',
  },
  reporter: reporters,
});
