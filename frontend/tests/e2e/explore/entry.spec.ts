import { expect, results, signIn, test } from "#tests/support/app.ts";

const harborLights = "./entry?reference=example.tv-tracker%3A%2F%2Fseries%2F20000001";

test("an entry opens level by level and leads back to the search", async ({ page, isMobile }) => {
  await page.goto("./?q=harbor+lights&source=example.media-server");
  await page.getByRole("link", { name: "Open Harbor Lights: The Complete Collection" }).click();
  await expect(results(page)).toHaveCount(4);
  await page.getByRole("link", { name: "Open Volume 1" }).click();
  await expect(results(page)).toHaveCount(2);
  await page.getByRole("link", { name: "Open Disc 2" }).click();
  await results(page).first().click();
  const details = page.getByRole(isMobile ? "dialog" : "complementary", { name: "Episode" });
  await expect(details.getByRole("heading", { name: /^TV Tracker/ })).toBeVisible();
  await page.keyboard.press("Escape");
  const trail = page.getByRole("navigation", { name: "Catalog hierarchy" });
  const up = async (name: string) => {
    if (isMobile) await trail.getByRole("button", { name: "Parent locations" }).click();
    await (isMobile ? page.getByRole("menuitem", { name }) : trail.getByRole("link", { name })).click();
  };
  await up("Volume 1");
  await expect(results(page)).toHaveCount(2);
  await up("Explore");
  await expect(page).toHaveURL(/\?q=harbor\+lights&source=example\.media-server$/);
});

test("an uneven entry flattens to every item and names where each one is", async ({ page }) => {
  await page.setViewportSize({ width: page.viewportSize()!.width, height: 2600 });
  await page.goto("./entry?reference=example.media-server%3A%2F%2Fseries%2F20000001");
  await page.getByRole("switch", { name: "Flatten" }).click();
  await expect(results(page)).toHaveCount(48);
  const row = (name: string) => page.getByRole("row").filter({ has: page.getByRole("link", { name, exact: true }) });
  await expect(row("Inspect Fog Signals")).toContainText("Volume 1 \u00b7 Disc 1");
  await expect(row("Inspect Glass Weather")).toContainText("Volume 3");
});

test("a column compares an entry with one source", async ({ page }) => {
  await page.goto(harborLights);
  await page.getByRole("button", { name: "Mapped to: All sources" }).click();
  await page.getByRole("menuitem", { name: "Anime Tracker" }).click();
  const season = page.getByRole("row").filter({ has: page.getByRole("link", { name: "Inspect Season 3" }) });
  await expect(season).toContainText("Harbor Lights: Third Watch");
  await expect(season).toContainText("8 of 10");
  await page.getByRole("combobox", { name: "Order" }).click();
  await page.getByRole("option", { name: "Absolute order" }).click();
  await expect(page).toHaveURL(/compare=example\.anime-tracker.*view=|view=.*compare=/);
  await expect(results(page).first()).toBeVisible();
});

test("selected parts become one side of a new mapping", async ({ page }) => {
  await signIn(page);
  await page.goto(`${harborLights}&path=Season+3`);
  for (const name of ["The Last Ferry Out", "Harbor Lights"])
    await page.getByRole("checkbox", { name: `Select ${name}`, exact: true }).click();
  await expect(page.getByText("2 selected")).toBeVisible();
  await page.getByRole("link", { name: "New mapping" }).last().click();
  const left = page.getByRole("dialog", { name: "New mapping" }).getByRole("region", { name: "Left side" });
  await expect(left).toContainText("Harbor Lights");
  await expect(left.getByRole("button", { name: "episode 9\u201310, order official, season 3" })).toBeVisible();
});
