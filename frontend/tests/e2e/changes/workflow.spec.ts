import { expect, results, signIn, test } from "#tests/support/app.ts";

test("a suggestion can be edited, staged, previewed and submitted for review", async ({ page }) => {
  await signIn(page);
  await results(page).first().click();
  await page.getByRole("link", { name: "Edit mapping" }).first().click();
  const editor = page.getByRole("dialog", { name: "New mapping" });
  await editor.getByRole("tab", { name: "DSL" }).click();
  const dsl = editor.getByRole("textbox", { name: "Mapping DSL" });
  await expect(dsl).toHaveValue(/<=>/);
  await editor.getByRole("tab", { name: "Guided" }).click();
  await expect(editor.getByRole("button", { name: "Swap sides" })).toBeVisible();
  await editor.getByRole("textbox", { name: "Note" }).fill("Checked <em>title</em> and year");
  await editor.getByRole("button", { name: "Stage mapping" }).click();
  await page.getByRole("link", { name: "Validate and inspect patch" }).click();
  await expect(page.getByText(/Checked <em>title<\/em> and year/)).toBeVisible();
  await page.getByRole("link", { name: "Back to draft" }).click();
  await expect(page.getByRole("navigation", { name: "Draft pagination" })).toContainText("Page 1");
  await expect(page.getByText("1 of 1", { exact: true })).toBeVisible();
  await page.getByRole("link", { name: "Validate and inspect patch" }).click();
  await page.getByRole("button", { name: "Split view" }).click();
  await page.reload();
  await expect(page.getByRole("button", { name: "Unified view" })).toBeVisible();
  await expect(page.getByText("54410649+eliasbenb@users.noreply.github.com")).toBeVisible();
  await page.getByRole("button", { name: "Open pull request" }).click();
  const pull = page.getByRole("link", { name: "Pull request #3" });
  await expect(pull).toHaveAttribute("href", "https://github.com/example/trakkin-demo/pull/3");
  await expect(page.getByText("open", { exact: true })).toBeVisible();
  const edit = page.getByRole("button", { name: "Edit submission" });
  const editing = page.getByText("Editing pull request #3");
  await edit.click();
  await expect(editing).toBeVisible();
  await page.getByRole("button", { name: "Discard revision" }).click();
  await expect(pull).toBeVisible();
  await edit.click();
  await expect(editing).toBeVisible();
  await results(page).first().click();
  await page.getByRole("link", { name: "Edit mapping" }).click();
  const staged = page.getByRole("dialog", { name: "Edit mapping" });
  await staged.getByRole("textbox", { name: "Note" }).fill("Adjusted after review");
  await staged.getByRole("button", { name: "Stage mapping" }).click();
  await page.getByRole("link", { name: "Validate and inspect patch" }).click();
  await expect(page.getByText(/Adjusted after review/)).toBeVisible();
  await page.getByRole("button", { name: "Update pull request" }).click();
  await expect(pull).toBeVisible();
  await page.getByRole("button", { name: "Withdraw", exact: true }).click();
  await page.getByRole("button", { name: "Confirm withdrawal" }).click();
  await expect(page.getByText("closed", { exact: true })).toBeVisible();
  await expect(edit).toHaveCount(0);
});

test("accept advances the queue and unstage removes the draft without submitting", async ({ page, isMobile }) => {
  await signIn(page);
  await results(page).first().click();
  const details = page.getByRole(isMobile ? "dialog" : "complementary", { name: "Review suggestion" });
  await expect(details.getByRole("table", { name: "Comparison" })).toBeVisible();
  const accepted = page.url();
  await details.getByRole("button", { name: "Accept", exact: true }).click();
  await expect(page).not.toHaveURL(accepted);
  await expect(details.getByRole("button", { name: "Accept", exact: true })).toBeEnabled();
  await page.keyboard.press("Escape");
  if (isMobile) await page.getByRole("button", { name: "Open navigation" }).click();
  await page.getByRole(isMobile ? "menuitem" : "link", { name: "Changes", exact: true }).click();
  await expect(page.getByRole("heading", { name: "Changes", exact: true })).toBeVisible();
  const staged = page.getByRole(isMobile ? "dialog" : "complementary", { name: "Staged change" });
  for (const count of [2, 1]) {
    await expect(results(page)).toHaveCount(count);
    await results(page).first().click();
    await expect(staged.getByRole("button", { name: "Copy record" })).toBeVisible();
    await staged.getByRole("button", { name: "Unstage" }).click();
  }
  const main = page.getByRole("main");
  await expect(main.getByRole("link", { name: "Validate and inspect patch" })).toHaveCount(0);
  await main.getByRole("link", { name: "Review suggestions" }).click();
  await expect(results(page).first()).toBeVisible();
});

test("admins can filter, review and publish a batch of suggestions directly", async ({ page }) => {
  await signIn(page);
  const filter = {
    match: "all",
    filters: [
      { field: "tier", op: "eq", values: ["commit"] },
      { field: "confidence", op: "ge", values: ["90"] },
    ],
  };
  await page.goto("./contribute?filter=" + encodeURIComponent(JSON.stringify(filter)));
  const choices = page.getByRole("checkbox", { name: /^Select (?!\d)/ });
  await choices.nth(0).click();
  await choices.nth(1).click();
  const [staged] = (await page.getByText(/ of \d+ draft slots/).innerText()).split(" ");
  await page.getByRole("button", { name: "Accept", exact: true }).click();
  const publish = page.getByRole("button", { name: "Publish directly" });
  await expect(publish).toBeVisible();
  const agreement = page.getByRole("checkbox", { name: /I agree/ });
  if (await agreement.count()) await agreement.click();
  await publish.click();
  const confirmation = page.getByRole("alertdialog", { name: "Publish directly?" });
  await expect(confirmation).toContainText(`Apply all ${staged} staged changes`);
  await expect(confirmation.getByRole("button", { name: "Publish to main" })).toBeVisible();
  await confirmation.getByRole("button", { name: "Cancel" }).click();
  await expect(page.getByRole("button", { name: "Open pull request" })).toBeEnabled();
  await publish.click();
  await confirmation.getByRole("button", { name: "Publish to main" }).click();
  await expect(page.getByText("Published to main. The mappings index will update shortly.")).toBeVisible();
  await expect(publish).toHaveCount(0);
});
