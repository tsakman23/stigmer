// Browser tests (web/viewer/e2e) against real stigmerd processes. They drive the Google Chrome
// already installed on the machine (channel "chrome"), so installing the dependencies downloads
// no browser. On CI the runner's preinstalled Chrome is used the same way.
import { defineConfig } from "@playwright/test";

const ci = process.env["CI"] !== undefined;

export default defineConfig({
  testDir: "e2e",
  fullyParallel: true,
  forbidOnly: ci,
  // A flaky test is a bug to fix, never to retry.
  retries: 0,
  workers: ci ? 2 : 4,
  timeout: 30_000,
  expect: { timeout: 10_000 },
  reporter: ci ? [["list"], ["html", { open: "never", outputFolder: "playwright-report" }]] : [["list"]],
  outputDir: "test-results",
  use: {
    channel: "chrome",
    headless: true,
    trace: "retain-on-failure",
    screenshot: "only-on-failure",
  },
});
