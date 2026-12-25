import { expect, inspector, results, signIn, test } from "#tests/support/app.ts";

test("a suggestion can be edited, submitted, revised and withdrawn", async ({ page }) => {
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
  await editor.getByRole("button", { name: "Save to draft" }).click();
  await page.getByRole("link", { name: "View draft" }).click();
  await expect(page.getByText("1 change", { exact: true })).toBeVisible();
  const review = page.getByRole("link", { name: "Review and submit" });
  await review.click();
  await expect(page.getByText(/Checked <em>title<\/em> and year/)).toBeVisible();
  await page.getByRole("link", { name: "Back to draft" }).click();
  await expect(results(page)).toHaveCount(1);
  await review.click();
  const split = page.getByRole("switch", { name: "Side by side" });
  await split.click();
  await page.reload();
  await expect(split).toBeChecked();
  await expect(page.getByText("54410649+eliasbenb@users.noreply.github.com")).toBeVisible();
  await page.getByRole("button", { name: "Open pull request" }).click();
  await page.getByRole("link", { name: "Inspect Pull request #3" }).click();
  await expect(page.getByRole("link", { name: "Open on GitHub" })).toHaveAttribute(
    "href",
    "https://github.com/example/trakkin-demo/pull/3",
  );
  const submitted = page.url();
  const edit = page.getByRole("button", { name: "Edit", exact: true });
  await edit.click();
  await expect(page.getByText("for pull request #3")).toBeVisible();
  await page.getByRole("button", { name: "Discard all" }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Discard all" }).click();
  await expect(page.getByRole("heading", { name: "Your draft is empty" })).toBeVisible();
  await page.goto(submitted);
  await edit.click();
  await expect(page.getByText("for pull request #3")).toBeVisible();
  await results(page).first().click();
  await page.getByRole("link", { name: "Edit mapping" }).click();
  const change = page.getByRole("dialog", { name: "Edit mapping" });
  await change.getByRole("textbox", { name: "Note" }).fill("Adjusted after review");
  await change.getByRole("button", { name: "Save to draft" }).click();
  await expect(change).toHaveCount(0);
  await page.keyboard.press("Escape");
  await review.click();
  await expect(page.getByText(/Adjusted after review/)).toBeVisible();
  await page.getByRole("button", { name: "Update pull request #3" }).click();
  await page.getByRole("link", { name: "Inspect Pull request #3" }).click();
  await page.getByRole("button", { name: "Withdraw" }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Withdraw" }).click();
  await expect(edit).toHaveCount(0);
  await expect(page.getByText("Closed", { exact: true }).first()).toBeVisible();
});

test("accepting advances the queue and changes can be discarded one by one", async ({ page, isMobile }) => {
  await signIn(page);
  const pair = page.getByRole("row").filter({ has: page.getByText("2 mappings", { exact: true }) });
  await pair.first().getByRole("link").click();
  const details = inspector(page, "Review suggestion");
  await expect(details.getByRole("table", { name: "Comparison" })).toBeVisible();
  const accepted = page.url();
  await details.getByRole("button", { name: "Accept", exact: true }).click();
  await expect(page).not.toHaveURL(accepted);
  await expect(details.getByRole("button", { name: "Accept", exact: true })).toBeEnabled();
  await page.keyboard.press("Escape");
  if (isMobile) await page.getByRole("button", { name: "Open navigation" }).click();
  await page.getByRole(isMobile ? "menuitem" : "link", { name: "Changes 2", exact: true }).click();
  await expect(page.getByRole("heading", { name: "Changes", exact: true })).toBeVisible();
  const change = inspector(page, "Change");
  await expect(results(page)).toHaveCount(2);
  await results(page).first().click();
  await expect(change).toContainText("1 / 2");
  await change.getByRole("button", { name: "Discard" }).click();
  await expect(change).toContainText("1 / 1");
  await change.getByRole("button", { name: "Discard" }).click();
  await expect(change).toHaveCount(0);
  const main = page.getByRole("main");
  await expect(main.getByRole("link", { name: "Review and submit" })).toHaveCount(0);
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
  const [count] = (await page.getByText(/^\d+ selected$/).innerText()).split(" ");
  await page.getByRole("button", { name: "Accept", exact: true }).click();
  const publish = page.getByRole("button", { name: "Publish directly" });
  await expect(publish).toBeVisible();
  const agreement = page.getByRole("checkbox", { name: /I agree/ });
  if (await agreement.count()) await agreement.click();
  await publish.click();
  const confirmation = page.getByRole("alertdialog", { name: "Publish directly?" });
  await expect(confirmation).toContainText(`This adds ${count} changes`);
  await expect(confirmation.getByRole("button", { name: "Publish to main" })).toBeVisible();
  await confirmation.getByRole("button", { name: "Cancel" }).click();
  await expect(page.getByRole("button", { name: "Open pull request" })).toBeEnabled();
  await publish.click();
  await confirmation.getByRole("button", { name: "Publish to main" }).click();
  await expect(page.getByRole("heading", { name: "Published to main" })).toBeVisible();
  await expect(publish).toHaveCount(0);
});
