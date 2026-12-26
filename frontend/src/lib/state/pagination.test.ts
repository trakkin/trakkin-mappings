import assert from "node:assert/strict";
import { test } from "node:test";
import { currentPage, pageSize, pagination, resultRange, searchScope } from "#/lib/state/pagination.ts";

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
  const first = pagination(url("?limit=10"), 10, 8, "a");
  assert.equal(first.previous, undefined);
  assert.equal(resultRange(first, 8), "1–8 · More results");
  first.remember?.();
  const second = pagination(url("?limit=5&cursor=a"), 5, 5, "b");
  assert.equal(resultRange(second, 5, 42), "9–13 of 42");
  second.remember?.();
  const last = pagination(url("?limit=5&cursor=b"), 5, 3, null);
  assert.equal(last.pageIndex, 2);
  assert.equal(last.previous?.searchParams.get("cursor"), "a");
  assert.equal(resultRange(last, 3), "14–16 of 16");
  const unrelated = pagination(url("?limit=5&cursor=b&q=sky"), 5, 3, null);
  assert.equal(unrelated.offset, null);
  assert.equal(resultRange(unrelated, 3), "3 results");
  assert.equal(unrelated.previous?.search, "?limit=5&q=sky");
});

test("the search scope follows filters across pages, selections and resizes", () => {
  const scope = searchScope(url("contribute?source=left&q=sky&limit=20"));
  assert.equal(searchScope(url("contribute?source=left&q=sky&cursor=b&selected=a&limit=5")), scope);
  assert.notEqual(searchScope(url("contribute?source=right&q=sky")), scope);
  assert.notEqual(searchScope(url("contribute?source=left&q=sky&filter=one")), scope);
});

test("a numbered list opens at the selected row, and never past its end", () => {
  assert.equal(currentPage(url("changes?page=1"), 8, 100, 40), 5);
  assert.equal(currentPage(url("changes?page=1"), 8, 100, -1), 1);
  assert.equal(currentPage(url("changes?page=9"), 8, 17, -1), 2);
  assert.equal(currentPage(url("changes?page=-1"), 8, 17), 0);
  assert.equal(currentPage(url("changes?page=bad"), 8, 17), 0);
  assert.equal(currentPage(url("changes?page=9"), 8, 0, -1), 0);
});

test("the last numbered page is bounded by the total", () => {
  const draft = pagination(url("changes?limit=8&page=12"), 8, 4, undefined, 100);
  assert.equal(draft.next, undefined);
  assert.equal(draft.previous?.searchParams.get("page"), "11");
  assert.equal(resultRange(draft, 4, 100), "97–100 of 100");
});
