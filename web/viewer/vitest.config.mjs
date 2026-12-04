// Unit tests only: the browser tests in e2e/ run under Playwright (npm run e2e), against real servers.
import { configDefaults, defineConfig } from "vitest/config";

export default defineConfig({
  test: {
    exclude: [...configDefaults.exclude, "e2e/**"],
  },
});
