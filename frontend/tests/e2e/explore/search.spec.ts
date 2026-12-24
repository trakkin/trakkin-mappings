import { expect, results, test } from "#tests/support/app.ts";

test("keyboard search brings the active filter into view on a narrow screen", async ({ page }) => {
  await page.setViewportSize({ width: 360, height: 760 });
  await page.goto("./sources");
  await page.getByRole("link", { name: /^Browse TV Tracker, .* mappings$/ }).click();
  const search = page.getByRole("search");
  const input = search.locator("input");
  await expect(page.getByRole("combobox", { name: "Source", exact: true })).toContainText("TV Tracker");
  await page.keyboard.press("/");
  await expect(input).toBeFocused();
  await expect(input).toBeInViewport({ ratio: 1 });
  await expect(search.getByRole("listbox")).toBeInViewport();
  await page.keyboard.press("Escape");
  await search.getByRole("button", { name: "Edit Mapped to is present" }).click();
  await expect(input).toBeInViewport({ ratio: 1 });
});

test("search finds entries by any of their titles, not by the titles of their episodes", async ({ page }) => {
  await page.goto("./");
  const input = page.getByRole("combobox", { name: "Search" });
  await input.fill("letters from the tide");
  await input.press("Enter");
  await expect(page).toHaveURL(/q=letters/);
  await expect(results(page).first()).toHaveAccessibleName("Inspect Letters from the Tide");
  await input.fill("fog signals");
  await input.press("Enter");
  await expect(page).toHaveURL(/q=fog/);
  await expect(page.getByRole("link", { name: "Inspect Harbor Lights", exact: true })).toHaveCount(0);
});

test("a mapping opens from its entry and leads back to it", async ({ page, isMobile }) => {
  await page.goto("./?q=harbor+lights&source=example.tv-tracker");
  await page.getByRole("link", { name: "Inspect Harbor Lights", exact: true }).click();
  const role = isMobile ? "dialog" : "complementary";
  const entry = page.getByRole(role, { name: "Catalog entry" });
  await expect(entry.getByRole("button", { name: "Previous" })).toBeDisabled();
  await expect(entry.getByRole("heading", { name: /^Anime Tracker/ })).toBeVisible();
  await expect(entry.getByRole("link", { name: "New mapping" })).toBeVisible();
  await entry.getByRole("link", { name: /Third Watch/ }).click();
  const mapping = page.getByRole(role, { name: "Mapping" });
  await expect(mapping.getByRole("button", { name: "Copy record" })).toBeVisible();
  await expect(mapping).toContainText("example.tv-tracker://");
  await expect(mapping).toContainText("example.anime-tracker://");
  const url = page.url();
  await mapping.getByRole("link", { name: "Edit mapping" }).click();
  const prompt = page.getByRole("alertdialog", { name: "Sign in to contribute" });
  await prompt.getByRole("button", { name: "Cancel" }).click();
  await expect(prompt).toHaveCount(0);
  await expect(page).toHaveURL(url);
  await page.keyboard.press("Escape");
  await expect(entry).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(entry).toHaveCount(0);
});

test("the workspace keeps entries in view and switches between a side panel and a drawer", async ({
  page,
  isMobile,
}) => {
  if (!isMobile) await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto("./");
  await expect(results(page).last()).toBeInViewport({ ratio: 1 });
  const count = await results(page).count();
  if (isMobile) {
    await results(page).last().click();
  } else {
    await results(page).first().click();
    const panel = page.getByRole("complementary", { name: "Catalog entry" });
    await expect(panel).toContainText(`1 / ${count}`);
    await expect(panel).toBeFocused();
    await expect(results(page).nth(count - 1)).toBeInViewport({ ratio: 1 });
    await expect(page.getByRole("navigation", { name: "Results pagination" })).toBeInViewport({ ratio: 1 });
    await expect(page.getByRole("main")).toHaveJSProperty("scrollTop", 0);
    await results(page).last().click();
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
