import { expect, signIn, test } from "#tests/support/app.ts";

test("the editor opens over the page, expands, and closes with Back", async ({ page, isMobile }) => {
  await signIn(page);
  const heading = page.getByRole("heading", { name: "Contribute", exact: true });
  await page.getByRole("link", { name: "New mapping" }).click();
  const editor = page.getByRole("dialog", { name: "New mapping" });
  await expect(editor).toBeVisible();
  await expect(page).toHaveURL(/contribute\?create=1$/);
  if (!isMobile) {
    const expand = editor.getByRole("button", { name: "Expand" });
    const collapse = editor.getByRole("button", { name: "Collapse" });
    await expand.click();
    await expect(collapse).toBeVisible();
    await page.reload();
    await collapse.click();
    await expect(expand).toBeVisible();
  }
  await editor.getByRole("tablist", { name: "Right side grouping" }).getByRole("tab", { name: "In order" }).click();
  await expect(editor.getByRole("button", { name: "Choose an entry" })).toHaveCount(3);
  await page.goBack();
  await expect(editor).toHaveCount(0);
  await expect(heading).toBeVisible();
  await expect(page).not.toHaveURL(/create=/);
});

test("a fresh DSL editor validates changes and preserves comments through guided editing", async ({ page }) => {
  await signIn(page);
  await page.getByRole("link", { name: "New mapping" }).click();
  const editor = page.getByRole("dialog", { name: "New mapping" });
  await editor.getByRole("tab", { name: "DSL" }).click();
  const dsl = editor.getByRole("textbox", { name: "Mapping DSL" });
  await dsl.fill("# Check both sides\nexample.tv-tracker://series/8 <=> example.anime-tracker://series/8");
  await editor.getByRole("tab", { name: "Guided" }).click();
  await editor.getByRole("button", { name: "Swap sides" }).click();
  await editor.getByRole("tab", { name: "DSL" }).click();
  await expect(dsl).toHaveValue(
    /# Check both sides\s+example.anime-tracker:\/\/series\/8 <=> example.tv-tracker:\/\/series\/8/,
  );
  await dsl.fill("incomplete");
  await expect(editor.getByRole("alert")).toBeVisible();
  await expect(editor.getByRole("button", { name: "Stage mapping" })).toBeDisabled();
  await editor.getByRole("button", { name: "Close mapping editor" }).click();
  await page.getByRole("alertdialog", { name: "Discard changes?" }).getByRole("button", { name: "Discard" }).click();
  await expect(editor).toHaveCount(0);
});

test("narrow screens support picker search, structure evidence, and native references", async ({ page }) => {
  await page.setViewportSize({ width: 375, height: 740 });
  await signIn(page);
  await page.getByRole("link", { name: "New mapping" }).click();
  const pick = page.getByRole("button", { name: "Choose an entry" });
  await pick.first().click();
  const search = page.getByRole("combobox", { name: "Search catalog" });
  await search.fill("Golden");
  await expect(page.getByRole("option").first()).toContainText("Golden");
  await search.press("Enter");
  await page.getByRole("button", { name: "All of it" }).click();
  await page.getByRole("combobox", { name: "Part", exact: true }).click();
  await page.getByRole("option", { name: /^Episode/ }).click();
  await page
    .getByRole("button", { name: /episode 1$/, pressed: false })
    .first()
    .click();
  await expect(page.getByRole("button", { name: /episode 1$/, pressed: true })).toBeVisible();
  await expect(page.getByRole("button", { expanded: true, name: /episode 1$/ })).toBeVisible();
  await page.getByText("Edit by hand").click();
  await expect(page.getByRole("textbox", { name: "Value" }).last()).toHaveValue("1");
  await pick.click();
  await search.fill("reader.private://book one");
  await page.getByRole("option", { name: /Use reference/ }).click();
  await expect(page.getByText("reader.private://book one", { exact: true })).toBeVisible();
  await expect(page.getByText(/^Ready/)).toBeVisible();
  expect(await page.locator("html").evaluate((root) => root.scrollWidth <= root.clientWidth)).toBe(true);
});

test("the position picker groups seasons and switches orders without extending ranges across them", async ({
  page,
}) => {
  const fields = [
    { name: "order", role: "view" },
    { name: "season", role: "segment" },
    { name: "episode", role: "ordinal" },
  ];
  const views = [
    { context: { order: "official" }, cursor: "7:2" },
    { context: { order: "alternate" }, cursor: "7:0" },
  ];
  await page.route("**/api/picker?*", (route) =>
    route.fulfill({
      json: [
        {
          reference: "example.tv-tracker://series/8",
          title: "Northstar",
          detail: "Series",
          image: null,
          link: null,
          parts: [{ target: "episode", fields }],
        },
      ],
    }),
  );
  await page.route("**/api/compose/positions?*", (route) => {
    const cursor = new URL(route.request().url()).searchParams.get("cursor");
    const alternate = cursor === "7:0";
    const context = views[alternate ? 1 : 0].context;
    const positions = alternate
      ? [
          [1, 8],
          [1, 9],
        ]
      : cursor === "7:4"
        ? [
            [1, 3],
            [2, 1],
          ]
        : [
            [1, 1],
            [1, 2],
          ];
    const rows = positions.map(([season, episode]) => ({
      context,
      coordinates: { episode: String(episode), season: String(season) },
      label: `order ${context.order} · episode ${episode} · season ${season}`,
      detail: "Northstar",
    }));
    return route.fulfill({ json: { views, rows, next: !cursor || cursor === "7:2" ? "7:4" : null, complete: true } });
  });

  await signIn(page);
  await page.getByRole("link", { name: "New mapping" }).click();
  const editor = page.getByRole("dialog", { name: "New mapping" });
  await editor.getByRole("button", { name: "Choose an entry" }).first().click();
  await page.getByRole("combobox", { name: "Search catalog" }).fill("Northstar");
  await page
    .getByRole("option", { name: /Northstar/ })
    .first()
    .click();
  await editor.getByRole("button", { name: "All of it" }).click();
  await editor.getByRole("combobox", { name: "Part", exact: true }).click();
  await page.getByRole("option", { name: /^Episode/ }).click();
  const season = editor.getByRole("group", { name: "Season 1" });
  const first = season.getByRole("button").first();
  await expect(first).toHaveText("1");
  await first.click();
  await editor.getByRole("button", { name: "Load more" }).click();
  await expect(season.getByRole("button")).toHaveCount(3);
  await season
    .getByRole("button")
    .last()
    .click({ modifiers: ["Shift"] });
  await expect(editor.getByRole("button", { name: "order official, season 1, episode 1–3" })).toBeVisible();
  await editor
    .getByRole("group", { name: "Season 2" })
    .getByRole("button")
    .click({ modifiers: ["Shift"] });
  await expect(first).toHaveAttribute("aria-pressed", "false");
  await editor.getByRole("combobox", { name: "Order", exact: true }).click();
  await page.getByRole("option", { name: "Alternate" }).click();
  await expect(first).toHaveText("8");
  await first.click({ modifiers: ["Shift"] });
  const summary = editor.getByRole("button", { name: "order alternate, season 1, episode 8" });
  await summary.click();
  await summary.click();
  await expect(first).toHaveAttribute("aria-pressed", "true");
  await expect(editor.getByRole("button", { name: "Load more" })).toHaveCount(0);
});
