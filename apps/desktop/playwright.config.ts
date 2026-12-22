import { tmpdir } from "node:os";
import { join } from "node:path";
import { defineConfig } from "@playwright/test";

export default defineConfig({
  testDir: "./tests",
  outputDir: process.env.ARLOTT_TEST_OUTPUT ?? join(tmpdir(), "arlott-playwright-results"),
  use: {
    baseURL: "http://127.0.0.1:1420",
    channel: process.env.ARLOTT_BROWSER_CHANNEL || undefined,
    launchOptions: { args: ["--use-gl=angle", "--use-angle=swiftshader", "--enable-unsafe-swiftshader"] },
  },
  webServer: {
    command: "npm run dev",
    url: "http://127.0.0.1:1420",
  },
});