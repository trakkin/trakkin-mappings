import { expect, results, test } from "#tests/support/app.ts";

test("keyboard search brings the active filter into view on a narrow screen", async ({ page }) => {
  await page.setViewportSize({ width: 360, height: 760 });
  await page.goto("./sources");
  await page.getByRole("link", { name: "Browse mappings for example.tv-tracker" }).click();
  const search = page.getByRole("search");
  const input = search.locator("input");
  await expect(search.getByRole("button", { name: "Run search" })).toBeInViewport({ ratio: 1 });
  await page.keyboard.press("/");
  await expect(input).toBeFocused();
  await expect(input).toBeInViewport({ ratio: 1 });
  await expect(search.getByRole("listbox")).toBeInViewport();
  await page.keyboard.press("Escape");
  await search
    .getByRole("button", { name: /^Edit / })
    .first()
    .click();
  await expect(input).toHaveValue("example.tv-tracker");
  await expect(input).toBeInViewport({ ratio: 1 });
});

test("mapping details keep titles separate from native references and respect result boundaries", async ({
  page,
  isMobile,
}) => {
  await page.goto("./");
  await expect(results(page).first()).toBeVisible();
  const count = await results(page).count();
  await page.getByRole("rowheader").first().click();
  const details = page.getByRole(isMobile ? "dialog" : "complementary", { name: "Mapping" });
  await expect(details.getByRole("button", { name: "Previous" })).toBeDisabled();
  await expect(details).toContainText(`1 / ${count}`);
  await page.keyboard.press("ArrowRight");
  await expect(details).toContainText(`2 / ${count}`);
  await page.keyboard.press("ArrowLeft");
  await expect(details).toContainText(`1 / ${count}`);
  await expect(details).toContainText("Equivalent");
  await expect(details.getByRole("link", { name: "Inspect entry" })).toHaveCount(2);
  await expect(details.getByRole("button", { name: "Copy record" })).toBeVisible();
  await expect(details).toContainText("example.tv-tracker://");
  await expect(details).toContainText("example.anime-tracker://");
  const url = page.url();
  await details.getByRole("link", { name: "Edit mapping" }).click();
  const prompt = page.getByRole("alertdialog", { name: "Sign in to contribute" });
  await prompt.getByRole("button", { name: "Cancel" }).click();
  await expect(prompt).toHaveCount(0);
  await expect(page).toHaveURL(url);
  await page.keyboard.press("Escape");
  await expect(details).toHaveCount(0);
  await results(page).last().click();
  await expect(details.getByRole("button", { name: "Next" })).toBeDisabled();
});

test("the workspace keeps mappings in view and switches between a side panel and a drawer", async ({
  page,
  isMobile,
}) => {
  if (!isMobile) await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto("./");
  const rows = page.getByRole("rowheader").filter({ has: results(page) });
  await expect(rows.first()).toBeVisible();
  const count = await rows.count();
  const copy = rows
    .first()
    .getByRole("button", { name: /Copy reference/ })
    .first();
  if (isMobile) {
    await expect(copy).toBeInViewport();
    await expect(page.getByRole("button", { name: "Run search", exact: true })).toBeInViewport();
    await results(page).last().click();
  } else {
    await expect(rows.last()).toBeInViewport({ ratio: 1 });
    await results(page).first().click();
    const panel = page.getByRole("complementary", { name: "Mapping" });
    await expect(panel).toContainText(`1 / ${count}`);
    await expect(panel).toBeFocused();
    await expect(rows.nth(count - 2)).toBeInViewport({ ratio: 1 });
    await rows.last().scrollIntoViewIfNeeded();
    await expect(rows.last()).toBeInViewport({ ratio: 1 });
    await expect(page.getByRole("navigation", { name: "Results pagination" })).toBeInViewport({ ratio: 1 });
    await expect(page.getByRole("main")).toHaveJSProperty("scrollTop", 0);
    await rows
      .last()
      .getByRole("link", { name: /^Inspect / })
      .click();
    await expect(panel).toContainText(`${count} / ${count}`);
    await page.keyboard.press("/");
    const search = page.getByRole("combobox", { name: "Search" });
    await expect(search).toBeFocused();
    await search.press("j");
    await search.press("Escape");
    await expect(panel).toContainText(`${count} / ${count}`);
    await page.setViewportSize({ width: 1024, height: 768 });
    await expect(panel).toHaveCount(0);
  }
  await expect(page.getByRole("dialog")).toContainText(`${count} / ${count}`);
  await page.keyboard.press("Escape");
  await expect(results(page).last()).toBeFocused();
});
