import { expect, results, signIn, signOut, test } from "#tests/support/app.ts";

test("anonymous visitors browse contributions and sign in when they act", async ({ page, isMobile }) => {
  await page.goto("./contribute");
  await results(page).first().click();
  const details = page.getByRole(isMobile ? "dialog" : "complementary", { name: "Review suggestion" });
  const prompt = page.getByRole("alertdialog", { name: "Sign in to contribute" });
  await details.getByRole("button", { name: /^Accept/ }).click();
  await prompt.getByRole("button", { name: "Cancel" }).click();
  await expect(prompt).toHaveCount(0);
  const url = page.url();
  await details.getByRole("button", { name: "Dismiss" }).click();
  await prompt.getByRole("button", { name: "Sign in with GitHub" }).click();
  await expect(page).toHaveURL(url);
  await expect(details.getByRole("button", { name: "Dismiss" })).toBeEnabled();
  await page.keyboard.press("Escape");
  await signOut(page);
  await expect(page.getByRole("link", { name: /Sign in/ })).toBeVisible();
  await page.goto("./changes");
  await page.getByRole("main").getByRole("link", { name: "Sign in with GitHub" }).click();
  await expect(page).toHaveURL(/\/changes$/);
  await expect(page.getByRole("heading", { name: "Changes", exact: true })).toBeVisible();
  await page.getByRole("main").getByRole("link", { name: "New mapping" }).click();
  await expect(page.getByRole("dialog", { name: "New mapping" })).toBeVisible();
});

test("administration and the review inbox enforce the signed-in session", async ({ page, isMobile }) => {
  await page.goto("./admin");
  await expect(page.getByText("Sign in to continue")).toBeVisible();
  await signIn(page);
  if (isMobile) {
    await page.getByRole("button", { name: "Open navigation" }).click();
    await page.getByRole("menuitem", { name: "Administration" }).click();
  } else {
    await page.getByRole("link", { name: "Administration" }).click();
  }
  await expect(page).toHaveTitle(/Administration/);
  await expect(page.getByRole("link", { name: "example/trakkin-demo" })).toHaveAttribute(
    "href",
    "https://github.com/example/trakkin-demo",
  );
  await expect(page.getByText("Enabled", { exact: true })).toBeVisible();
  const accounts = page.getByRole("table", { name: "Accounts" });
  await expect(accounts.getByRole("row", { name: /reader-100/ })).toContainText("Contributor");
  await expect(page.getByRole("link", { name: "reader-100" })).toHaveAttribute("href", "https://github.com/reader-100");
  await page.goto("./changes/review");
  await results(page).first().click();
  const review = page.getByRole("link", { name: "Review on GitHub" });
  await expect(page.getByText(/^Submitted by reader-101/)).toBeVisible();
  await expect(review).toHaveAttribute("href", "https://github.com/example/trakkin-demo/pull/2");
  await page.keyboard.press("j");
  await expect(page.getByText(/^Submitted by reader-100/)).toBeVisible();
  await expect(review).toHaveAttribute("href", "https://github.com/example/trakkin-demo/pull/1");
  await page.keyboard.press("Escape");
  await expect(review).toHaveCount(0);
  await signOut(page);
  await expect(page.getByRole("link", { name: /Sign in/ })).toBeVisible();
  expect((await page.request.get("./api/admin")).status()).toBe(401);
});
