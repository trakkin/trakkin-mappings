import { expect, results, test } from "#tests/support/app.ts";

test("an entry opens from a filtered list and closes without losing the search", async ({ page, isMobile }) => {
  await page.goto("./");
  const home = page.getByRole("link", { name: /^Trakkin Mappings/ });
  await expect(home).toBeVisible();
  const brand = home.locator("img");
  await brand.evaluate(async (image: HTMLImageElement) => image.decode());
  if (isMobile) {
    await page.getByRole("button", { name: "Open navigation" }).click();
    await expect(page.getByRole("menuitem", { name: "Sources" })).toBeVisible();
    await expect(page.getByRole("menuitem", { name: "Administration" })).toHaveCount(0);
    await page.keyboard.press("Escape");
  } else {
    await expect(page.getByRole("link", { name: "Administration" })).toHaveCount(0);
  }
  await page.getByRole("combobox", { name: "Source", exact: true }).click();
  await page.getByRole("option", { name: "TV Tracker" }).click();
  await page.getByRole("button", { name: "Add filter", exact: true }).click();
  const search = page.getByRole("search");
  for (const name of ["TV Tracker", "Episode count", "at least"])
    await search.getByRole("option", { name, exact: true }).click();
  await search.getByRole("combobox", { name: "Episode count at least" }).fill("1");
  await page.keyboard.press("Enter");
  const chip = page.getByRole("button", { name: "Edit TV Tracker \u00b7 Episode count at least 1", exact: true });
  await expect(chip).toBeVisible();
  const count = await results(page).count();
  const trigger = results(page).nth(count - 2);
  await expect(trigger).toBeInViewport({ ratio: 1 });
  const workspace = page.getByRole("main");
  await trigger.click();
  const details = page.getByRole(isMobile ? "dialog" : "complementary", { name: "Catalog entry" });
  await expect(details).toContainText(`${count - 1} / ${count}`);
  await expect(details).toContainText("example.tv-tracker://");
  await expect(details.getByRole("button", { name: /Copy reference/ })).toBeVisible();
  await expect(details.getByRole("heading", { name: "Source metadata" })).toBeVisible();
  await expect(details.getByRole("definition").first()).toBeVisible();
  await expect(workspace).toHaveJSProperty("scrollTop", 0);
  await page.reload();
  await expect(details.getByRole("heading", { name: "Source metadata" })).toBeVisible();
  await expect(workspace).toHaveJSProperty("scrollTop", 0);
  await page.keyboard.press("j");
  await expect(details).toContainText(`${count} / ${count}`);
  await page.keyboard.press("k");
  await expect(details).toContainText(`${count - 1} / ${count}`);
  await page.keyboard.press("Escape");
  await expect(details).toHaveCount(0);
  await expect(trigger).toBeFocused();
  await expect(chip).toBeVisible();
  await page.getByRole("button", { name: "Next page" }).click();
  await expect(page).toHaveURL(/cursor=/);
  await expect(chip).toBeVisible();
});

test("pages fit the workspace and survive a reload", async ({ page }) => {
  await page.goto("./");
  const nav = page.getByRole("navigation", { name: "Results pagination" });
  const next = nav.getByRole("button", { name: "Next page" });
  const previous = nav.getByRole("button", { name: "Previous page" });
  await expect(previous).toBeDisabled();
  await expect(nav).toBeInViewport({ ratio: 1 });
  await expect(results(page).last()).toBeInViewport({ ratio: 1 });
  const count = await results(page).count();
  await expect(page.getByText(`1\u2013${count} \u00b7 More results`, { exact: true })).toBeVisible();
  await next.click();
  await expect(nav).toContainText("Page 2");
  const second = await results(page).first().getAttribute("href");
  await expect(page.getByText(new RegExp(`^${count + 1}\u2013${count * 2} `))).toBeVisible();
  await next.click();
  await expect(nav).toContainText("Page 3");
  await page.reload();
  await expect(nav).toContainText("Page 3");
  await previous.click();
  await expect(nav).toContainText("Page 2");
  await expect(results(page).first()).toHaveAttribute("href", second!);
  await page.setViewportSize({ width: 960, height: 480 });
  await expect.poll(() => results(page).count()).toBeLessThan(count);
  await expect(nav).toContainText("Page 2");
  await expect(results(page).last()).toBeInViewport({ ratio: 1 });
  await previous.click();
  await expect(previous).toBeDisabled();
  await expect(nav).toBeInViewport({ ratio: 1 });
  await expect(page.getByRole("main")).toHaveJSProperty("scrollTop", 0);
});

test("the API bounds pages and lists every entry once", async ({ request }) => {
  const list = async (query: Record<string, string>) =>
    (await request.get("./api/entries?" + new URLSearchParams(query))).json();
  const first = await list({ limit: "150" });
  expect(first.entries).toHaveLength(100);
  const last = await list({ limit: "150", cursor: first.next });
  expect(last.next).toBeNull();
  const references = [...first.entries, ...last.entries].map(({ reference }) => reference);
  expect(new Set(references).size).toBe(references.length);
  const { sources } = await (await request.get("./api/sources")).json();
  expect(references).toHaveLength(sources.reduce((total: number, { entries }: any) => total + entries, 0));
  expect((await list({ limit: "0" })).entries).toHaveLength(1);
});
