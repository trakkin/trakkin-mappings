import assert from "node:assert/strict";
import { test } from "node:test";
import { pageSize, pagination, resultRange, searchScope } from "#/lib/state/pagination.ts";

const url = (path: string) => new URL(path, "https://example.org/print/");

test("a page fits whole rows, from one through one hundred", () => {
  assert.equal(pageSize(10, 55), 1);
  assert.equal(pageSize(109, 55), 1);
  assert.equal(pageSize(110, 55), 2);
  assert.equal(pageSize(11000, 55), 100);
});

test("ranges follow actual rows through short pages, changes of size and the end", (context) => {
  const entries = new Map<string, string>();
  const sessionStorage = {
    getItem: (key: string) => entries.get(key) ?? null,
    setItem: (key: string, value: string) => entries.set(key, value),
  };
  Object.defineProperty(globalThis, "window", { configurable: true, value: { sessionStorage } });
  context.after(() => {
    Reflect.deleteProperty(globalThis, "window");
  });
  const first = pagination(url("?limit=10"), 8, "?limit=10&cursor=a");
  assert.equal(first.previous, undefined);
  assert.equal(resultRange(first, 8), "1–8 · More results");
  first.remember?.();
  const second = pagination(url("?limit=5&cursor=a"), 5, "?limit=5&cursor=b");
  assert.equal(resultRange(second, 5, 42), "9–13 of 42");
  second.remember?.();
  const last = pagination(url("?limit=5&cursor=b"), 3, null);
  assert.equal(last.pageIndex, 2);
  assert.equal(last.previous?.searchParams.get("cursor"), "a");
  assert.equal(resultRange(last, 3), "14–16 of 16");
  const unrelated = pagination(url("?limit=5&cursor=b&q=sky"), 3, null);
  assert.equal(unrelated.offset, null);
  assert.equal(resultRange(unrelated, 3), "3 results");
  assert.equal(unrelated.previous?.search, "?limit=5&q=sky");
});

test("the search scope follows filters and revisions across pages and resizes", () => {
  const scope = searchScope(url("contribute?queue=suggestions&q=sky&revision=a&limit=20"));
  assert.equal(searchScope(url("contribute?queue=suggestions&q=sky&cursor=b&revision=a&limit=5")), scope);
  assert.notEqual(searchScope(url("contribute?queue=suggestions&q=sky&revision=b")), scope);
  assert.notEqual(searchScope(url("contribute?queue=suggestions&q=sky&revision=a&filter=one")), scope);
});

test("the last draft page is bounded by the full draft count", () => {
  const draft = pagination(url("changes?limit=8&page=12"), 4, null, 100);
  assert.equal(draft.next, undefined);
  assert.equal(draft.previous?.searchParams.get("page"), "11");
  assert.equal(resultRange(draft, 4, 100), "97–100 of 100");
});
