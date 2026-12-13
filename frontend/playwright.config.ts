import { defineConfig, devices } from "@playwright/test";

const browsers = [
  {
    name: "desktop",
    path: "/previews/reader-2/",
    use: { ...devices["Desktop Chrome"], viewport: { width: 1440, height: 960 } },
  },
  { name: "firefox", path: "/", use: { ...devices["Desktop Firefox"], viewport: { width: 1440, height: 960 } } },
  { name: "mobile", path: "/video/", use: devices["Pixel 10"] },
];

const projects = browsers.map(({ name, path, use }, index) => {
  const port = 18728 + index;
  // Each browser shares one demo account and its draft across test files.
  return { name, workers: 1, use: { ...use, baseURL: `http://127.0.0.1:${port}${path}` } };
});

export default defineConfig({
  testDir: "./tests/e2e",
  forbidOnly: true,
  outputDir: "test-results",
  reporter: "line",
  retries: 0,
  timeout: 60_000,
  globalTimeout: 600_000,
  use: { trace: "retain-on-failure" },
  projects,
  webServer: projects.map(({ use: { baseURL } }) => ({
    command: `cargo run --locked -p trakkin-mappings-cli --features bundled --example demo -- --temporary --size tiny --port ${new URL(baseURL).port}`,
    cwd: "../crates",
    env: { TRAKKIN_MAPPINGS_WEB_PUBLIC_URL: baseURL },
    url: new URL("/livez", baseURL).href,
    timeout: 180_000,
    gracefulShutdown: { signal: "SIGTERM", timeout: 10_000 },
  })),
});
