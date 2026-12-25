import { expect, test as base, type Page } from "@playwright/test";

export { expect };

export const test = base.extend({
  page: async ({ page }, use) => {
    const errors: Error[] = [];
    page.on("pageerror", (error) => errors.push(error));
    await use(page);
    expect(errors).toEqual([]);
  },
});

export async function signIn(page: Page) {
  await page.goto("./login");
  await expect(page.getByRole("heading", { name: "Contribute", exact: true })).toBeVisible();
}

export async function signOut(page: Page) {
  const account = page.getByRole("button", { name: "Account", exact: true });
  await expect(account).not.toContainText("Admin");
  await account.click();
  await expect(page.getByRole("menuitem", { name: /GitHub profile|eliasbenb/ })).toHaveAttribute(
    "href",
    "https://github.com/eliasbenb",
  );
  await page.getByRole("menuitem", { name: "Sign out" }).click();
}

export function results(page: Page) {
  return page.getByRole("link", { name: /^Inspect / });
}

export function inspector(page: Page, title: string) {
  const name = { name: title, exact: true };
  return page.getByRole("complementary", name).or(page.getByRole("dialog", name));
}
