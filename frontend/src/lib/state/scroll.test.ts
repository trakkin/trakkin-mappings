import assert from "node:assert/strict";
import { test } from "node:test";
import type { RouteId } from "$app/types";
import { resultsKey } from "#/lib/state/scroll.ts";

test("a list keeps its position while something is open beside it", () => {
  const key = (id: RouteId, query = "") =>
    resultsKey({
      route: { id },
      url: new URL(`https://example.test/preview/video${id}?${query}`),
    });
  assert.equal(key("/(explore)", "q=sky"), key("/(explore)", "q=sky&selected=left%3A%2F%2F1&limit=5"));
  assert.equal(key("/entry", "reference=1"), key("/entry", "reference=1&selected=Season+1&compare=right"));
  assert.equal(key("/changes/(draft)", "page=1"), key("/changes/(draft)", "page=1&selected=a"));
  assert.equal(key("/changelog"), key("/changelog", "day=2026-12-23&change=added&item=3"));

  assert.notEqual(key("/(explore)", "q=sky"), key("/(explore)", "q=sky&cursor=2"));
  assert.notEqual(key("/(explore)", "q=sky"), key("/(explore)", "q=sky&filter=one"));
  assert.notEqual(key("/(explore)", "q=sky"), key("/contribute/not-mapped", "q=sky"));
  assert.notEqual(key("/entry", "reference=1"), key("/entry", "reference=1&path=Season+1"));
  assert.notEqual(key("/changes/(draft)", "page=1"), key("/changes/(draft)", "page=2"));
  assert.notEqual(key("/changelog"), key("/changelog", "date=2026-11-20"));
  assert.notEqual(key("/admin", "q=a"), key("/admin", "q=b"));
});
