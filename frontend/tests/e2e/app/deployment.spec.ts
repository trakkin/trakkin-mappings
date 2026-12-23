import { expect, test } from "#tests/support/app.ts";

test("the deployment mounts public routes separately from internal health checks", async ({ request, baseURL }) => {
  const root = new URL(baseURL!);
  const prefix = root.pathname.slice(0, -1);
  for (const path of ["/livez", "/readyz"]) expect((await request.get(path)).status()).toBe(200);
  if (prefix) {
    const redirect = await request.get(prefix + "?q=sky%20blue", { maxRedirects: 0 });
    expect(redirect.status()).toBe(308);
    expect(redirect.headers().location).toBe(root.pathname + "?q=sky%20blue");
    for (const path of ["/", "/api/session", "/login", "/auth/github/callback", "/licenses.txt", prefix + "-other/"])
      expect((await request.get(path, { maxRedirects: 0 })).status()).toBe(404);
    expect((await request.post("/webhooks/github")).status()).toBe(404);
  }
  const data = Buffer.alloc(129 * 1024);
  expect((await request.post("./webhooks/github", { data })).status()).toBe(401);
  expect((await request.post("./logout", { form: { csrf: "x".repeat(data.length) } })).status()).toBe(413);
  expect((await request.get("./api/unknown")).status()).toBe(404);
  expect((await request.get("./_app/missing.js")).status()).toBe(404);
});

test("GitHub sign-in and sign-out scope cookies and redirects to this deployment", async ({ page, baseURL }) => {
  const root = new URL(baseURL!);
  const prefix = root.pathname.slice(0, -1);
  const request = page.request;
  const login = await request.get("./login", { maxRedirects: 0 });
  const authorize = new URL(login.headers().location);
  expect(authorize.origin).toBe(root.origin);
  expect(authorize.pathname).toBe(prefix + "/login/oauth/authorize");
  expect(authorize.searchParams.get("redirect_uri")).toBe(new URL("auth/github/callback", root).href);
  const scope = `Path=${prefix || "/"}; HttpOnly; SameSite=Lax; Max-Age=`;
  expect(login.headers()["set-cookie"]).toMatch(/^trakkin_oauth=/);
  expect(login.headers()["set-cookie"]).toContain(scope + "600");
  expect(login.headers()["set-cookie"]).not.toMatch(/Domain=|Secure/i);
  const approval = await request.get(authorize.href, { maxRedirects: 0 });
  const signIn = await request.get(approval.headers().location, { maxRedirects: 0 });
  expect(signIn.headers().location).toBe(prefix + "/contribute");
  const cookies = signIn
    .headersArray()
    .filter(({ name }) => name.toLowerCase() === "set-cookie")
    .map(({ value }) => value);
  expect(cookies).toEqual([expect.stringContaining(scope + "604800"), "trakkin_oauth=; " + scope + "0"]);
  expect(cookies[0]).toMatch(/^trakkin_session=/);
  expect(cookies[0]).not.toMatch(/Domain=|Secure/i);
  const context = page.context();
  expect(await context.cookies(root.href)).toMatchObject([{ name: "trakkin_session", path: prefix || "/" }]);
  if (prefix) {
    const home = await page.goto("./");
    expect(await home!.request().headerValue("cookie")).toContain("trakkin_session=");
    const sibling = new URL(prefix + "-other/", root).href;
    const sent = page.waitForRequest(sibling);
    await page.evaluate(async (url) => {
      await fetch(url);
    }, sibling);
    expect(await (await sent).headerValue("cookie")).toBeNull();
  }
  const { account } = await (await request.get("./api/session")).json();
  const logout = await request.post("./logout", { form: { csrf: account.csrf }, maxRedirects: 0 });
  expect(logout.headers().location).toBe(root.pathname);
  expect(logout.headers()["set-cookie"]).toBe("trakkin_session=; " + scope + "0");
  expect(await context.cookies(root.href)).toEqual([]);
  for (const [next, destination] of [
    ["/changes?submitted=true", "/changes?submitted=true"],
    ["//example.test/", "/contribute"],
    ["/\\example.test/", "/contribute"],
  ]) {
    const attempt = await request.get(`./login?${new URLSearchParams({ next })}`, { maxRedirects: 0 });
    const approved = await request.get(attempt.headers().location, { maxRedirects: 0 });
    const returned = await request.get(approved.headers().location, { maxRedirects: 0 });
    expect(returned.headers().location).toBe(prefix + destination);
  }
});
