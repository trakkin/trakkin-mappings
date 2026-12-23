import { expect, signIn, test } from "#tests/support/app.ts";

test("accounts search matches GitHub usernames and IDs above publication", async ({ page }) => {
  await signIn(page);
  await page.goto("./admin");
  const users = page.getByRole("table", { name: "Accounts" });
  const search = page.getByRole("searchbox", { name: "Search accounts" });
  await expect(page.getByRole("main").getByRole("heading", { level: 2 })).toHaveText([
    "Maintenance",
    "Recent jobs",
    "Accounts",
    "Publication",
  ]);
  await search.fill("ADER-100");
  await expect(users.getByRole("link")).toHaveText(["reader-100"]);
  await expect(search).toBeFocused();
  await page.reload();
  await expect(search).toHaveValue("ADER-100");
  await expect(users.getByRole("link")).toHaveText(["reader-100"]);
  await search.fill("54410649");
  await expect(users.getByRole("link")).toHaveText(["eliasbenb"]);
  await search.fill("no matching account");
  await expect(users).toContainText("No matching accounts.");
  await search.clear();
  await expect(users).toContainText("reader-100");
  await expect(users).toContainText("eliasbenb");
});

test("jobs and accounts page independently while active jobs stay visible", async ({ page }) => {
  await signIn(page);
  const admin = await (await page.request.get("./api/admin")).json();
  await page.route("**/api/admin?*", (route) => {
    const first = new URL(route.request().url()).searchParams.get("page") === "0";
    const accounts = Array.from({ length: first ? 20 : 1 }, (_, index) => {
      const id = first ? index + 1 : 21;
      return { role: "Contributor", account: { ...admin.accounts[0].account, id, login: `account-${id}` } };
    });
    return route.fulfill({ json: { ...admin, accounts, has_more: first } });
  });
  await page.route("**/api/admin/jobs?*", (route) => {
    const params = new URL(route.request().url()).searchParams;
    const first = params.get("page") === "0";
    const run = { job: "sync", origin: "admin", queued_at: "2026-06-01 12:00:00" };
    const recent = Array.from({ length: first ? 5 : 1 }, (_, index) => ({
      ...run,
      id: first ? 6 - index : 1,
      status: "succeeded",
      finished_at: "2026-06-01 12:00:12",
    }));
    return route.fulfill({
      json: {
        sources: [],
        overview: {
          timings: [],
          active: [{ ...run, id: 7, status: "running" }],
          recent: recent.filter((item) => !params.has("job") || item.job === params.get("job")),
          has_more: first && !params.has("job"),
        },
      },
    });
  });
  await page.goto("./admin");
  const jobs = page.getByRole("navigation", { name: "Recent jobs" });
  const accounts = page.getByRole("navigation", { name: "Accounts" });
  const history = page.getByRole("table", { name: "Recent jobs" });
  const users = page.getByRole("table", { name: "Accounts" });
  await expect(history.locator("tbody tr")).toHaveCount(5);
  await expect(users.locator("tbody tr")).toHaveCount(20);
  await jobs.getByRole("button", { name: "Next page" }).click();
  await expect(history.locator("tbody tr")).toHaveCount(1);
  await expect(history).toContainText("#1");
  await expect(page.getByRole("region", { name: "Active job #7" })).toBeVisible();
  await accounts.getByRole("button", { name: "Next page" }).click();
  await expect(users.locator("tbody tr")).toHaveCount(1);
  await expect(users).toContainText("account-21");
  await expect(jobs).toContainText("Page 2");
  await expect(accounts.getByRole("button", { name: "Next page" })).toBeDisabled();
  await jobs.getByRole("button", { name: "Previous page" }).click();
  await expect(history.locator("tbody tr")).toHaveCount(5);
  await expect(accounts).toContainText("Page 2");
  await jobs.getByRole("button", { name: "Next page" }).click();
  await expect(jobs).toContainText("Page 2");
  await page.getByLabel("Filter by job type").click();
  await page.getByRole("option", { name: "Propose mappings" }).click();
  await expect(history).toContainText("No completed jobs of this type.");
  await expect(jobs).toContainText("Page 1");
  await expect(page.getByRole("region", { name: "Active job #7" })).toBeVisible();
  await expect(accounts).toContainText("Page 2");
  await page.getByRole("searchbox", { name: "Search accounts" }).fill("account");
  await expect(accounts).toContainText("Page 1");
  await expect(users.locator("tbody tr")).toHaveCount(20);
  await accounts.getByRole("button", { name: "Next page" }).click();
  await expect(users).toContainText("account-21");
  expect(new URL(page.url()).searchParams.get("q")).toBe("account");
  await expect(history).toContainText("No completed jobs of this type.");
});
