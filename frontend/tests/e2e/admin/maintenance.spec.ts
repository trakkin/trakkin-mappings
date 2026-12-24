import { expect, results, signIn, test } from "#tests/support/app.ts";

test("demo admins can run maintenance against the local catalog", async ({ page }) => {
  await signIn(page);
  await page.goto("./admin");
  await expect(page.getByRole("heading", { name: "Maintenance" })).toBeVisible();
  await page.getByLabel("Source for sync and indexing").click();
  await page.getByRole("option", { name: "example.tv-tracker" }).click();
  const history = page.getByRole("table", { name: "Recent jobs" });
  await expect(page.getByText("No completed jobs yet.")).toBeVisible();
  for (const label of ["Sync and index sources", "Index saved records", "Update corpus", "Propose mappings"]) {
    await page.getByRole("button", { name: `Run now · ${label}` }).click();
    const row = history.getByRole("row").filter({ hasText: label }).first();
    await expect(row).toContainText("Succeeded", { timeout: 15_000 });
    if (label.includes("sources") || label.includes("records")) await expect(row).toContainText("example.tv-tracker");
  }
  await page.reload();
  await expect(history.getByText("Succeeded")).toHaveCount(4);
  const jobType = page.getByLabel("Filter by job type");
  await jobType.click();
  await page.getByRole("option", { name: "Update corpus" }).click();
  await expect(history.getByText("Succeeded")).toHaveCount(1);
  await expect(history).toContainText("Update corpus");
  await jobType.click();
  await page.getByRole("option", { name: "All job types" }).click();
  await expect(history.getByText("Succeeded")).toHaveCount(4);
  await history.getByRole("button", { name: "Propose mappings" }).click();
  await page
    .getByRole("dialog", { name: "Propose mappings" })
    .getByRole("link", { name: "Review suggestions" })
    .click();
  await expect(page).toHaveURL(/\/contribute$/);
  await expect(results(page).first()).toBeVisible();
});

test("running discovery requires confirmation when auto-publish is enabled", async ({ page }) => {
  await signIn(page);
  const jobs = await (await page.request.get("./api/admin/jobs")).json();
  await page.route("**/api/admin/jobs?*", (route) => route.fulfill({ json: { ...jobs, auto_publish: true } }));
  await page.goto("./admin");
  await expect(page.getByText("Auto-publish on")).toBeVisible();
  await page.getByRole("button", { name: "Run now · Propose mappings" }).click();
  const confirmation = page.getByRole("alertdialog", { name: "Run proposals with auto-publish?" });
  await expect(confirmation.getByRole("button", { name: "Run and publish" })).toBeVisible();
  await confirmation.getByRole("button", { name: "Cancel" }).click();
  await expect(confirmation).toHaveCount(0);
});

test("admins can cancel discovery until finalization starts", async ({ page }) => {
  await signIn(page);
  let status = "running";
  await page.route("**/api/admin/jobs*", async (route) => {
    if (route.request().method() === "POST") {
      expect(route.request().postDataJSON()).toMatchObject({ action: "cancel", id: 42 });
      status = "cancelling";
      return route.fulfill({ status: 202, json: { id: 42 } });
    }
    const run = {
      job: "discovery",
      id: 42,
      origin: "admin",
      status,
      queued_at: "2026-01-01T00:00:00Z",
      started_at: "2026-01-01T00:00:00Z",
      progress: "Matching records: match (2/2) (00:04:03 elapsed)",
    };
    return route.fulfill({ json: { sources: [], overview: { timings: [], active: [run], recent: [] } } });
  });
  await page.goto("./admin");
  const job = page.getByRole("region", { name: "Active job #42" });
  await expect(job).toContainText("match (2/2) (00:04:03 elapsed)");
  const cancel = job.getByRole("button", { name: "Cancel", exact: true });
  await cancel.click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Cancel job" }).click();
  await expect(job).toContainText("Cancelling");
  await expect(cancel).toHaveCount(0);
  status = "finalizing";
  await page.reload();
  await expect(job).toContainText("Finishing");
  await expect(job.getByRole("button")).toHaveCount(0);
});

test("admins can follow and cancel a sync without blocking navigation", async ({ page }) => {
  await signIn(page);
  const session = await (await page.request.get("./api/session")).json();
  let status = "";
  await page.route("**/api/admin/jobs*", async (route) => {
    const request = route.request();
    if (request.method() === "POST") {
      const submitted = request.postDataJSON();
      expect(submitted.csrf).toBe(session.account.csrf);
      if (submitted.action === "run") {
        expect(submitted).toMatchObject({ job: "sync", source: "example.left" });
        status = "running";
      } else {
        expect(submitted).toMatchObject({ action: "cancel", id: 42 });
        status = "cancelled";
      }
      return route.fulfill({ status: 202, json: { id: 42 } });
    }
    const run = {
      job: "sync",
      id: 42,
      source: "example.left",
      origin: "admin",
      status,
      queued_at: "2026-01-01T00:00:00Z",
      finished_at: status === "cancelled" ? "2026-01-01T00:00:12Z" : null,
      progress: "Waiting for upstream lock",
    };
    return route.fulfill({
      json: {
        corpus: true,
        discovery: true,
        sources: ["example.left"],
        overview: {
          timings: [{ job: "sync" }, { job: "corpus" }],
          active: status === "running" ? [run] : [],
          recent: status === "cancelled" ? [run] : [],
          has_more: false,
        },
      },
    });
  });
  await page.goto("./admin");
  await page.getByLabel("Source for sync and indexing").click();
  await page.getByRole("option", { name: "example.left" }).click();
  const sync = page.getByRole("button", { name: "Run now · Sync and index sources" });
  await sync.click();
  await expect(sync).toBeDisabled();
  await expect(page.getByRole("button", { name: "Run now · Update corpus" })).toBeEnabled();
  await page.reload();
  await expect(page.getByText("Waiting for upstream lock")).toBeVisible();
  await page.getByRole("button", { name: "Cancel", exact: true }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Cancel job" }).click();
  await expect(sync).toBeEnabled();
  await page.getByRole("table", { name: "Recent jobs" }).getByRole("button").click();
  await expect(page.getByRole("button", { name: "Run again" })).toBeEnabled();
});
