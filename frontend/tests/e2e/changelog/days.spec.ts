import { expect, test } from "#tests/support/app.ts";

test("a day opens its changed mappings and their details", async ({ page, isMobile }) => {
  await page.goto("./changelog");
  const yesterday = page.getByRole("region", { name: /^Yesterday/ });
  const toggle = yesterday.getByRole("button", { name: /^Yesterday/ });
  await expect(toggle).toHaveAttribute("aria-expanded", "false");
  await expect(yesterday.getByRole("listitem")).toHaveCount(0);
  await toggle.click();
  await expect(yesterday.getByRole("button", { name: /new$/ })).toHaveAttribute("aria-pressed", "true");
  await expect(yesterday.getByRole("listitem").nth(0)).toContainText("Not equivalent");
  await expect(yesterday.getByRole("listitem").nth(1)).toContainText("1\u201324");
  await yesterday.getByRole("button", { name: /updated$/ }).click();
  await expect(yesterday.getByRole("listitem")).toHaveCount(2);
  await yesterday.getByRole("listitem").first().getByRole("link").click();
  const details = page.getByRole(isMobile ? "dialog" : "complementary", { name: "Mapping" });
  await expect(details).toContainText("1 / 2");
  await expect(details).toContainText(/\+\s*example.tv-tracker:\/\/series\/3 :: episode\(episode=1\.\.24\)/);
  await expect(details).toContainText(/\u2212\s*example.tv-tracker:\/\/series\/3 :: episode\(episode=1\.\.12\)/);
  await page.keyboard.press("j");
  await expect(details).toContainText("2 / 2");
  await page.reload();
  await expect(details).toContainText("2 / 2");
  await details.getByRole("button", { name: "Close details" }).click();
  await expect(details).toHaveCount(0);
  await expect(yesterday.getByRole("listitem")).toHaveCount(2);
  await toggle.click();
  await expect(yesterday.getByRole("listitem")).toHaveCount(0);
});

test("a large day is read page by page and by source", async ({ page, isMobile }) => {
  await page.goto("./changelog");
  const day = page.getByRole("region", { name: /2025/ });
  await day.getByRole("button", { name: /new$/ }).click();
  const pages = day.getByRole("navigation");
  await expect(pages).toContainText("Page 1");
  const first = await day.getByRole("listitem").first().textContent();
  const size = await day.getByRole("listitem").count();
  await day.getByRole("listitem").last().getByRole("link").click();
  const details = page.getByRole(isMobile ? "dialog" : "complementary", { name: "Mapping" });
  await expect(details).toContainText("What changed");
  await page.keyboard.press("j");
  await expect(page).toHaveURL(new RegExp(`item=${size}$`));
  await expect(details).toContainText("What changed");
  await details.getByRole("button", { name: "Close details" }).click();
  await expect(pages).toContainText("Page 2");
  await pages.getByRole("button", { name: "Previous page" }).click();
  await expect(day.getByRole("listitem").first()).toHaveText(first!);
  await day.getByLabel("Sources").click();
  await page.getByRole("option", { name: "Media Server" }).click();
  await expect(day.getByRole("listitem")).toHaveCount(1);
  await expect(day).toContainText("1\u20131 of 1");
});

test("a source that has not finished is named on its day", async ({ page }) => {
  await page.goto("./changelog");
  const day = page.getByRole("region").filter({ hasText: "Anime Tracker incomplete" });
  await expect(day).toHaveCount(1);
  await day.getByRole("button", { name: /entries/ }).click();
  await expect(day.getByRole("definition").first()).toHaveText(/\+17\s*~64\s*Incomplete/);
});

test("a date opens the days up to it and links keep that page", async ({ page, isMobile }) => {
  await page.goto("./changelog");
  const days = page.getByRole("main").getByRole("region");
  const dates = page.getByRole("navigation", { name: "Changelog dates" });
  await expect(days).toHaveCount(4);
  await expect(dates.getByRole("button", { name: "Later days" })).toBeDisabled();
  await expect(dates.getByRole("button", { name: "Earlier days" })).toBeDisabled();
  await dates.getByLabel("Jump to date").fill("2025-06-01");
  await expect(page).toHaveURL(/changelog\?date=2025-06-01$/);
  await expect(days).toHaveCount(1);
  await days.getByRole("button", { name: /new$/ }).click();
  await days.getByRole("listitem").first().getByRole("link").click();
  const details = page.getByRole(isMobile ? "dialog" : "complementary", { name: "Mapping" });
  await expect(details).toContainText("What changed");
  await page.reload();
  await expect(details).toContainText("What changed");
  await details.getByRole("button", { name: "Close details" }).click();
  await expect(page).toHaveURL(/changelog\?date=2025-06-01$/);
  await dates.getByRole("button", { name: "Later days" }).click();
  await expect(page).toHaveURL(/changelog$/);
  await expect(days).toHaveCount(4);
});
