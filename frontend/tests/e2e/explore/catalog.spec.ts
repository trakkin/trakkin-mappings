import { expect, results, test } from "#tests/support/app.ts";

test("a filtered catalog entry can be opened directly and closed without losing the search", async ({
  page,
  isMobile,
}) => {
  await page.goto("./?context=catalog");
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
  await page.getByRole("button", { name: "Add filter", exact: true }).click();
  for (const name of [/^Identifiers/, /^Namespace/, /^is$/, /^example.tv-tracker$/])
    await page.getByRole("option", { name }).click();
  await expect(page.getByRole("button", { name: "Edit Namespace is example.tv-tracker", exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: "Remove Namespace is example.tv-tracker", exact: true })).toBeVisible();
  await expect(page.getByRole("rowheader").first()).toContainText("example.tv-tracker://");
  await expect(
    page
      .getByRole("rowheader")
      .first()
      .getByRole("button", { name: /Copy reference/ }),
  ).toBeVisible();
  const count = await results(page).count();
  const trigger = results(page).nth(count - 2);
  await expect(trigger).toBeInViewport({ ratio: 1 });
  const workspace = page.getByRole("main");
  await trigger.click();
  const details = page.getByRole(isMobile ? "dialog" : "complementary", { name: "Catalog entry" });
  await expect(details).toContainText(`${count - 1} / ${count}`);
  await expect(details.getByRole("heading", { name: "Source metadata" })).toBeVisible();
  await expect(details.getByRole("definition").first()).toBeVisible();
  await expect(workspace).toHaveJSProperty("scrollTop", 0);
  await page.reload();
  await expect(details).toContainText("Reviewed mappings");
  await expect(workspace).toHaveJSProperty("scrollTop", 0);
  await page.keyboard.press("j");
  await expect(details).toContainText(`${count} / ${count}`);
  await page.keyboard.press("k");
  await expect(details).toContainText(`${count - 1} / ${count}`);
  await page.keyboard.press("Escape");
  await expect(details).toHaveCount(0);
  await expect(trigger).toBeFocused();
  await expect(page).toHaveURL(/filter=/);
  await page.getByRole("button", { name: "Next page" }).click();
  await expect(page).toHaveURL(/cursor=/);
  await expect(page.getByRole("rowheader").first()).toContainText("example.tv-tracker://");
});

test("catalog pagination fits the workspace and preserves cursors across reloads", async ({ page }) => {
  await page.goto("./?context=catalog");
  const nav = page.getByRole("navigation", { name: "Results pagination" });
  const next = nav.getByRole("button", { name: "Next page" });
  const previous = nav.getByRole("button", { name: "Previous page" });
  await expect(previous).toBeDisabled();
  await expect(nav).toBeInViewport({ ratio: 1 });
  await expect(page.getByRole("rowheader").last()).toBeInViewport({ ratio: 1 });
  const count = await results(page).count();
  const { total } = await (await page.request.get("./api/explore?context=catalog&limit=1")).json();
  await expect(page.getByText(`1–${count} of ${total}`, { exact: true })).toBeVisible();
  await next.click();
  await expect(nav).toContainText("Page 2");
  const second = await results(page).first().getAttribute("aria-label");
  await expect(page.getByText(`${count + 1}–${count * 2} of ${total}`, { exact: true })).toBeVisible();
  await next.click();
  await expect(nav).toContainText("Page 3");
  await page.reload();
  await expect(nav).toContainText("Page 3");
  await previous.click();
  await expect(nav).toContainText("Page 2");
  await expect(results(page).first()).toHaveAttribute("aria-label", second!);
  await page.setViewportSize({ width: 960, height: 480 });
  await expect.poll(() => results(page).count()).toBeLessThan(count);
  await expect(nav).toContainText("Page 2");
  await expect(results(page).first()).toHaveAttribute("aria-label", second!);
  await expect(results(page).last()).toBeInViewport({ ratio: 1 });
  await previous.click();
  await expect(previous).toBeDisabled();
  await expect(nav).toBeInViewport({ ratio: 1 });
  await expect(page.getByRole("main")).toHaveJSProperty("scrollTop", 0);
});

test("the API bounds pages and preserves the last catalog cursor", async ({ request }) => {
  const first = await (await request.get("./api/explore?context=catalog&limit=150")).json();
  expect(first.rows).toHaveLength(100);
  const query = new URL(first.next, "https://example.org").search;
  const last = await (await request.get("./api/explore" + query)).json();
  expect(last.rows).toHaveLength(first.total - first.rows.length);
  expect(last.next).toBeNull();
  expect(last.total).toBe(first.total);
  expect(first.rows.map((row: { key: string }) => row.key)).not.toContain(last.rows[0].key);
  const tiny = await (await request.get("./api/explore?limit=0")).json();
  expect(tiny.rows).toHaveLength(1);
});
