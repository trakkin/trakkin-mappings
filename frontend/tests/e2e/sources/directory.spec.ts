import { readFile } from "node:fs/promises";
import { expect, results, signIn, test } from "#tests/support/app.ts";

test("source counts open the entries they count", async ({ page }) => {
  await page.goto("./sources");
  const card = page.getByRole("region", { name: "TV Tracker" });
  const entries = card.getByRole("link", { name: /^Browse TV Tracker, \d+ entries$/ });
  const count = Number((await entries.innerText()).match(/\d+/)![0]);
  await card.getByRole("link", { name: /^Browse TV Tracker, \d+ mappings$/ }).click();
  await expect(page.getByRole("button", { name: "Edit Mapped to is present" })).toBeVisible();
  await expect(results(page).first()).toBeVisible();
  await page.goBack();
  await entries.click();
  await expect(page.getByRole("combobox", { name: "Source", exact: true })).toContainText("TV Tracker");
  const listed = await (await page.request.get("./api/entries?source=example.tv-tracker&limit=100")).json();
  expect(listed.entries).toHaveLength(count);
});

test("a coverage cell opens the entries that are still missing", async ({ page }) => {
  await signIn(page);
  await page.goto("./sources");
  const row = page.getByRole("table", { name: "Entries mapped to each source" }).getByRole("row", {
    name: /^TV Tracker Show/,
  });
  const [, total] = (await row.innerText()).match(/Show\s+(\d+)/)!;
  const cell = row.getByRole("link", { name: /%/ }).first();
  const [, count] = (await cell.innerText()).match(/%\s*(\d+)/)!;
  await cell.click();
  await expect(page).toHaveURL(/contribute\/not-mapped\?source=example\.tv-tracker&unmapped=example\.anime-tracker/);
  await expect(results(page).first()).toBeVisible();
  const { search } = new URL(page.url());
  const missing = await (await page.request.get(`./api/entries${search}&limit=100`)).json();
  expect(missing.entries).toHaveLength(Number(total) - Number(count));
});

test("the catalog card shows its icon and attribution even without an indexed corpus", async ({ page }) => {
  const iconUrl = "https://cdn.example.org/archive.svg";
  const icon = await readFile(new URL(import.meta.resolve("@trakkin/brand/alternate/icon.svg")));
  await page.route(iconUrl, (route) => route.fulfill({ contentType: "image/svg+xml", body: icon }));
  await page.route("**/api/sources", (route) =>
    route.fulfill({
      json: {
        mappings: null,
        sources: [
          {
            namespace: "example.archive",
            icon_url: iconUrl,
            entries: 42,
            mappings: 0,
            types: [{ label: "Book", entries: 42, mapped: {} }],
            attribution: {
              name: "Archive",
              url: "https://archive.example.org",
              note: "Sourced through the example API.",
            },
          },
        ],
      },
    }),
  );
  await page.goto("./sources");
  const card = page.getByRole("region", { name: "Archive" });
  await expect(card.locator("img")).toHaveAttribute("src", iconUrl);
  await card.locator("img").evaluate((image: HTMLImageElement) => image.decode());
  await expect(card.getByText("42", { exact: true })).toBeVisible();
  await expect(card.getByText("Mappings")).toHaveCount(0);
  await expect(card.getByRole("link", { name: "Archive", exact: true })).toHaveAttribute(
    "href",
    "https://archive.example.org",
  );
  await expect(card.getByText("Sourced through the example API.")).toBeVisible();
  await expect(page.getByRole("table")).toHaveCount(0);
});
