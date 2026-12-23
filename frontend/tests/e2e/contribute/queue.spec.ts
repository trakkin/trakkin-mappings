import { expect, results, signIn, test } from "#tests/support/app.ts";

test("suggestion tools open a negative assertion without dismissing the match", async ({ page, isMobile }) => {
  await signIn(page);
  await expect(page.getByRole("rowheader").first()).not.toContainText("Current");
  await results(page).first().click();
  const details = page.getByRole(isMobile ? "dialog" : "complementary", { name: "Review suggestion" });
  await details.getByRole("link", { name: "Create negative assertion" }).click();
  const editor = page.getByRole("dialog", { name: "New mapping" });
  await editor.getByRole("tab", { name: "DSL" }).click();
  await expect(editor.getByRole("textbox", { name: "Mapping DSL" })).toHaveValue(/!<=>/);
  await page.goBack();
  await expect(details.getByRole("button", { name: /^Accept/ })).toBeVisible();
});

test("entry comparison preserves spelling and only highlights substantive differences", async ({ page }) => {
  await page.route("**/api/contribute*", async (route) => {
    const queue = await (await route.fetch()).json();
    if (queue.preview) {
      queue.preview.labels = [
        ["Kind", "Movie", "MOVIE"],
        ["Year", "2024", "2025"],
        ["Status", "Finished", "finished"],
      ];
    }
    await route.fulfill({ json: queue });
  });
  await page.goto("./contribute");
  await results(page).first().click();
  const table = page.getByRole("table", { name: "Entry comparison" });
  await expect(table.getByText("MOVIE", { exact: true })).toBeVisible();
  await expect(table.getByText("finished", { exact: true })).toBeVisible();
  await expect(table.getByRole("cell", { name: /differs/i })).toHaveText([/2025/]);
});

test("outdated suggestions explain why they can only be dismissed", async ({ page, isMobile }) => {
  await page.route("**/api/contribute*", async (route) => {
    const queue = await (await route.fetch()).json();
    await route.fulfill({ json: { ...queue, acceptable: false, edit: null, negative: null } });
  });
  await page.goto("./contribute");
  await results(page).first().click();
  const details = page.getByRole(isMobile ? "dialog" : "complementary", { name: "Review suggestion" });
  await expect(details.getByText(/This suggestion is out of date/)).toBeVisible();
  await expect(details.getByRole("button", { name: "Dismiss" })).toBeVisible();
  await expect(details.getByRole("button", { name: /^Accept/ })).toHaveCount(0);
  await expect(details.getByRole("link", { name: "Edit mapping" })).toHaveCount(0);
});

test("unmapped entries include open metadata and structure in the queue", async ({ page, isMobile }) => {
  await page.goto("./contribute?queue=unmapped");
  await results(page).first().click();
  const details = page.getByRole(isMobile ? "dialog" : "complementary", { name: "Review entry" });
  await expect(details.getByRole("heading", { name: "Source metadata" })).toBeVisible();
  await expect(details.getByRole("definition").first()).toBeVisible();
  await expect(details.getByRole("link", { name: "New mapping" })).toBeVisible();
  await details.getByRole("link", { name: "Show known children" }).click();
  await expect(details.getByRole("heading", { name: "Known children" })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page).toHaveURL(/contribute\?queue=unmapped/);
});

test("suggestion selections survive paging and clear with the search", async ({ page }) => {
  await signIn(page);
  const first = page.getByRole("checkbox", { name: "Select suggestion 1", exact: true });
  const next = page.getByRole("button", { name: "Next page" });
  await expect(next).toBeEnabled();
  await first.click();
  await next.click();
  await expect(page.getByRole("navigation", { name: "Results pagination" })).toContainText("Page 2");
  await expect(first).not.toBeChecked();
  await first.click();
  await page.getByRole("button", { name: "Previous page" }).click();
  await expect(page.getByRole("navigation", { name: "Results pagination" })).toContainText("Page 1");
  await expect(first).toBeChecked();
  await first.click();
  await expect(page.getByRole("button", { name: "Stage and review" })).toBeVisible();
  await page.getByRole("combobox", { name: /Search/ }).fill("sky");
  await page.getByRole("button", { name: "Run search" }).click();
  await expect(page).toHaveURL(/q=sky/);
  await expect(page.getByRole("button", { name: "Stage and review" })).toHaveCount(0);
});
