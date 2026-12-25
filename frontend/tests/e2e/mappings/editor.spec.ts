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
  await expect(editor.getByRole("button", { name: "Choose an entry" })).toHaveCount(2);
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
  await expect(editor.getByRole("button", { name: "Save to draft" })).toBeDisabled();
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
  await page.getByRole("combobox", { name: "Part", exact: true }).click();
  await page.getByRole("option", { name: /^Episode/ }).click();
  await page
    .getByRole("button", { name: /episode 1$/, pressed: false })
    .first()
    .click();
  await expect(page.getByRole("button", { name: /episode 1$/, pressed: true })).toBeVisible();
  await page.getByRole("button", { name: "Edit by hand" }).click();
  await expect(page.getByRole("textbox", { name: "Episode" })).toHaveValue("1");
  await pick.click();
  await search.fill("reader.private://book one");
  await page.getByRole("option", { name: "reader.private://book one" }).click();
  await expect(page.getByText("reader.private://book one", { exact: true })).toBeVisible();
  await expect(page.getByText(/^Ready/)).toBeVisible();
  expect(await page.locator("html").evaluate((root) => root.scrollWidth <= root.clientWidth)).toBe(true);
});

test("positions pair up between two entries, whether a source numbers or names them", async ({ page, isMobile }) => {
  const field = (name: string, role: string) => ({ name, role });
  const numbered = [field("order", "view"), field("season", "segment"), field("episode", "ordinal")];
  const listed = (reference: string, title: string, fields: object[]) => ({
    entry: { reference, title, other_title: null, source_url: null, image: null, kind: "Series", year: "2020" },
    parts: [{ target: "episode", fields }],
  });
  await page.route("**/api/picker?*", (route) =>
    route.fulfill({
      json: [
        listed("example.tv-tracker://series/900", "Northstar", numbered),
        listed("example.media-server://series/900", "Northstar Collection", [field("episode", "ordinal")]),
      ],
    }),
  );
  const views = ["official", "alternate"].map((order) => ({ context: { order }, cursor: order }));
  const row = (context: object, coordinates: object, within: string | null, title: string) => ({
    context,
    coordinates,
    within,
    title,
    label: "",
    date: null,
    minutes: null,
  });
  const episode = (order: string, season: string, number: string) =>
    row({ order }, { season, episode: number }, `Volume ${season}`, `Part ${number}`);
  const pages: Record<string, object> = {
    official: { views, rows: [episode("official", "1", "1"), episode("official", "1", "2")], next: "more" },
    more: { views, rows: [episode("official", "1", "3"), episode("official", "2", "1")], next: null },
    alternate: { views, rows: [episode("alternate", "1", "8"), episode("alternate", "1", "9")], next: null },
    names: {
      views: [],
      rows: ["Prologue", "1", "2"].map((name) => row({}, { episode: name }, null, `Part ${name}`)),
      next: null,
    },
  };
  await page.route("**/api/compose/positions?*", (route) => {
    const params = new URL(route.request().url()).searchParams;
    const first = params.get("reference")?.startsWith("example.media-server") ? "names" : "official";
    return route.fulfill({ json: { ...pages[params.get("cursor") ?? first], complete: true } });
  });

  await signIn(page);
  await page.getByRole("link", { name: "New mapping" }).click();
  const editor = page.getByRole("dialog", { name: "New mapping" });
  for (const title of [/^Northstar(?! Collection)/, /^Northstar Collection/]) {
    await editor.getByRole("button", { name: "Choose an entry" }).first().click();
    await page.getByRole("combobox", { name: "Search catalog" }).fill("Northstar");
    await page.getByRole("option", { name: title }).click();
    await editor.getByRole("combobox", { name: "Part", exact: true }).last().click();
    await page.getByRole("option", { name: "Episode" }).click();
  }
  const positions = editor.getByRole("region", { name: "Positions" });
  const volume = positions.getByRole("group", { name: "Volume 1" });
  const numbers = volume.getByRole("button", { name: /episode/ });
  const all = volume.getByRole("checkbox", { name: "Volume 1" });
  await expect(positions.getByText("Choose what matches on each side.")).toBeVisible();
  await volume.getByRole("button", { name: "Volume 1" }).click();
  await numbers.first().click();
  await numbers.last().click({ modifiers: ["Shift"] });
  await expect(all).toBeChecked();
  await numbers.nth(1).click();
  await expect(volume).toContainText("2 of 3");
  await positions.getByRole("checkbox", { name: "Every episode" }).click();
  await expect(positions.getByText("1 without a match")).toBeVisible();
  await expect(editor.getByRole("button", { name: "Save to draft" })).toBeDisabled();
  await all.click();
  await expect(positions.getByText("3 pairs")).toBeVisible();
  await expect(positions.getByText("without a match")).toHaveCount(0);

  await editor.getByRole("tab", { name: "DSL" }).click();
  await expect(editor.getByRole("textbox", { name: "Mapping DSL" })).toHaveValue(
    /episode=1\.\.3, .* <=> \[.*episode=Prologue\), .*episode=1\.\.2\)\]/,
  );
  await editor.getByRole("tab", { name: "Guided" }).click();
  await positions.getByRole("tab", { name: "List" }).click();
  const chosen = positions.getByRole("button", { pressed: true });
  await expect(chosen).toHaveText([
    "1 Part 1",
    "2 Part 2",
    "3 Part 3",
    "Prologue Part Prologue",
    "1 Part 1",
    "2 Part 2",
  ]);
  const [left, right] = [await chosen.nth(0).boundingBox(), await chosen.nth(3).boundingBox()];
  expect(left?.y).toBe(right?.y);

  await positions.getByRole("tab", { name: "Grid" }).click();
  await editor.getByRole("combobox", { name: "Order", exact: true }).click();
  await page.getByRole("option", { name: "Alternate order" }).click();
  await expect(numbers).toHaveText(["8", "9"]);
  await expect(all).not.toBeChecked();
  if (!isMobile) {
    await numbers.first().hover();
    await page.mouse.down();
    await numbers.last().hover();
    await page.mouse.up();
    await expect(all).toBeChecked();
  }
});

test("a side can hold several entries that follow one another", async ({ page }) => {
  await signIn(page);
  await page.getByRole("link", { name: "New mapping" }).click();
  const editor = page.getByRole("dialog", { name: "New mapping" });
  const right = editor.getByRole("region", { name: "Right side" });
  await right.getByRole("button", { name: "Choose an entry" }).click();
  await page.getByRole("combobox", { name: "Source" }).last().click();
  await page.getByRole("option", { name: "Anime Tracker" }).click();
  await page.getByRole("combobox", { name: "Search catalog" }).last().fill("harbor lights");
  const options = page.getByRole("option", { name: /Harbor Lights/ });
  await expect(options.filter({ hasText: "TV Tracker" })).toHaveCount(0);
  await options.first().click();
  await right.getByRole("button", { name: "Add another entry" }).click();
  await expect(page.getByRole("heading", { name: "Recent entries" })).toBeVisible();
  await options.first().click();
  await expect(right.getByRole("tab", { name: "In order" })).toHaveAttribute("aria-selected", "true");
  await right.getByRole("button", { name: "Remove entry" }).last().click();
  await expect(right.getByRole("tab")).toHaveCount(0);
});
