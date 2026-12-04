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
  // No HTML report: like a failure's error-context.md (which Playwright always writes, with a text
  // snapshot of the page), it can hold the throwaway tokens and invites a test types or reads.
  reporter: [["list"]],
  outputDir: "test-results",
  use: {
    channel: "chrome",
    headless: true,
    // Traces record every request, cookie and typed value, tokens and invites included: off unless
    // asked for on the command line while debugging (npm run e2e -- --trace retain-on-failure),
    // and never uploaded. Tests that show a secret on the page turn screenshots off.
    trace: "off",
    screenshot: "only-on-failure",
  },
});
