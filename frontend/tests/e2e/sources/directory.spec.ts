import { readFile } from "node:fs/promises";
import { expect, test } from "#tests/support/app.ts";

test("source counts open filtered mappings and catalog entries", async ({ page }) => {
  await page.goto("./sources");
  const name = "example.tv-tracker";
  const card = page.getByRole("region", { name });
  await expect(card.locator("img")).toHaveCount(0);
  const catalog = card.getByRole("link", { name: `Browse catalog for ${name}` });
  await expect(catalog).toHaveText(/50\s*Catalog items/);
  await expect(page.getByRole("link", { name: "Browse all catalog items" })).toHaveText("102 items");
  const mappings = card.getByRole("link", { name: `Browse mappings for ${name}` });
  await expect(mappings).toHaveText(/\d+\s*Mappings/);
  await mappings.click();
  await expect(page.getByRole("rowheader").first()).toContainText(name);
  await page.goBack();
  await catalog.click();
  await expect(page.getByRole("button", { name: "Edit Namespace is example.tv-tracker" })).toBeVisible();
  await expect(page.getByRole("rowheader").first()).toContainText(name);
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
            published: false,
            items: 42,
            mappings: 0,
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
  await expect(card.getByRole("link", { name: "Archive" })).toHaveAttribute("href", "https://archive.example.org");
  await expect(card.getByText("Sourced through the example API.")).toBeVisible();
  await expect(page.getByRole("link", { name: /Browse/ })).toHaveCount(0);
});
