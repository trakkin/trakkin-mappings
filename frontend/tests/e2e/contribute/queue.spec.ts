import { expect, results, signIn, test } from "#tests/support/app.ts";

test("suggestion tools open a negative assertion without dismissing the match", async ({ page, isMobile }) => {
  await signIn(page);
  await results(page).first().click();
  const details = page.getByRole(isMobile ? "dialog" : "complementary", { name: "Review suggestion" });
  await details.getByRole("link", { name: "Create negative assertion" }).first().click();
  const editor = page.getByRole("dialog", { name: "New mapping" });
  await editor.getByRole("tab", { name: "DSL" }).click();
  await expect(editor.getByRole("textbox", { name: "Mapping DSL" })).toHaveValue(/!<=>/);
  await page.goBack();
  await expect(details.getByRole("button", { name: /^Accept/ })).toBeVisible();
});

test("a comparison only highlights values that really differ", async ({ page }) => {
  await page.route("**/api/suggestion?*", async (route) => {
    const suggestion = await (await route.fetch()).json();
    const facts = [
      { label: "Type", left: "Movie", right: "MOVIE" },
      { label: "Year", left: "2024", right: "2025" },
      { label: "Items", left: "12", right: null },
    ];
    await route.fulfill({ json: { ...suggestion, facts } });
  });
  await page.goto("./contribute");
  await results(page).first().click();
  const table = page.getByRole("table", { name: "Comparison" });
  await expect(table.getByText("MOVIE", { exact: true })).toBeVisible();
  await expect(table.getByRole("cell", { name: /differs/i })).toHaveText([/2025/]);
});

test("outdated suggestions explain why they can only be dismissed", async ({ page, isMobile }) => {
  await page.route("**/api/suggestions?*", async (route) => {
    const list = await (await route.fetch()).json();
    for (const pair of list.pairs) pair.current = false;
    await route.fulfill({ json: list });
  });
  await page.goto("./contribute");
  await results(page).first().click();
  const details = page.getByRole(isMobile ? "dialog" : "complementary", { name: "Review suggestion" });
  await expect(details.getByText(/This suggestion is out of date/)).toBeVisible();
  await expect(details.getByRole("button", { name: "Dismiss" })).toBeVisible();
  await expect(details.getByRole("button", { name: /^Accept/ })).toHaveCount(0);
});

test("an entry without a mapping can be mapped to a search result", async ({ page, isMobile }) => {
  await signIn(page);
  await page.goto("./contribute/not-mapped");
  await page.getByRole("combobox", { name: "Source", exact: true }).click();
  await page.getByRole("option", { name: "TV Tracker" }).click();
  await page.getByRole("combobox", { name: "Not mapped to", exact: true }).click();
  await page.getByRole("option", { name: "Anime Tracker" }).last().click();
  await expect(page).toHaveURL(/unmapped=example\.anime-tracker/);
  const input = page.getByRole("combobox", { name: "Search" });
  await input.fill("the cartographers");
  await input.press("Enter");
  await page.getByRole("link", { name: "Inspect The Cartographers", exact: true }).click();
  const details = page.getByRole(isMobile ? "dialog" : "complementary", { name: "Review entry" });
  await expect(details.getByRole("heading", { name: "Find it at Anime Tracker" })).toBeVisible();
  await details.getByRole("link", { name: "Map to The Cartographers", exact: true }).click();
  const editor = page.getByRole("dialog", { name: "New mapping" });
  await editor.getByRole("tab", { name: "DSL" }).click();
  await expect(editor.getByRole("textbox", { name: "Mapping DSL" })).toHaveValue(
    /example\.tv-tracker:\/\/series\/20000002 <=> example\.anime-tracker:\/\/series\/20000006/,
  );
});

test("suggestion selections survive paging and clear with the search", async ({ page }) => {
  await signIn(page);
  const first = page.getByRole("row").nth(1).getByRole("checkbox");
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
  await expect(page.getByRole("button", { name: "Accept", exact: true })).toBeVisible();
  const input = page.getByRole("combobox", { name: "Search" });
  await input.fill("sky");
  await input.press("Enter");
  await expect(page).toHaveURL(/q=sky/);
  await expect(page.getByRole("button", { name: "Accept", exact: true })).toHaveCount(0);
});

test("positions left over on both sides can be mapped to each other", async ({ page, isMobile }) => {
  await signIn(page);
  await page.goto("./contribute/partly-mapped");
  await page.getByRole("link", { name: /^Inspect Harbor Lights: Third Watch/ }).click();
  const details = page.getByRole(isMobile ? "dialog" : "complementary", { name: "Partly mapped" });
  const compose = details.getByRole("button", { name: "New mapping" });
  await details.getByRole("button", { name: "Episode 9", exact: true }).click();
  await expect(compose).toBeDisabled();
  await details.getByRole("button", { name: "Episode 10", exact: true }).click({ modifiers: ["Shift"] });
  await details.getByRole("button", { name: "Season 3", exact: true }).click();
  await expect(details.getByText("2 and 2 selected")).toBeVisible();
  await compose.click();
  const editor = page.getByRole("dialog", { name: "New mapping" });
  await editor.getByRole("tab", { name: "DSL" }).click();
  await expect(editor.getByRole("textbox", { name: "Mapping DSL" })).toHaveValue(
    /episode\(episode=9\.\.10\) <=> .*episode\(episode=9\.\.10, order=official, season=3\)/,
  );
});

test("a dismissed pair leaves the partly mapped entries", async ({ page, isMobile }) => {
  await signIn(page);
  await page.goto("./contribute/partly-mapped");
  const pair = page.getByRole("link", { name: /^Inspect Morning Bell/ });
  await pair.click();
  const details = page.getByRole(isMobile ? "dialog" : "complementary", { name: "Partly mapped" });
  await details.getByRole("button", { name: "Dismiss" }).click();
  await expect(details).toHaveCount(0);
  await expect(results(page).first()).toBeVisible();
  await expect(pair).toHaveCount(0);
});
