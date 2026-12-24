import assert from "node:assert/strict";
import { test } from "node:test";
import type { RouteId } from "$app/types";
import { resultsKey } from "#/lib/state/scroll.ts";

test("result positions follow the inspector across deployment paths", () => {
  const key = (id: RouteId, query = "") =>
    resultsKey({
      route: { id },
      url: new URL(`https://example.test/preview/video${id}?${query}`),
    });
  assert.equal(key("/", "context=catalog&q=sky"), key("/entity", "context=catalog&reference=left%3A%2F%2F1&q=sky"));
  assert.equal(key("/", "context=catalog"), key("/entity", "reference=left%3A%2F%2F1"));
  assert.equal(key("/", "context=mappings"), key("/mapping/[id]", "context=mappings"));
  assert.equal(key("/"), key("/mapping/[id]"));
  assert.equal(key("/contribute"), key("/contribute", "queue=suggestions&item=first"));
  assert.equal(key("/contribute", "queue=unmapped"), key("/contribute", "queue=unmapped&item=12"));
  assert.equal(key("/changes", "preview=true&file=1"), key("/changes", "preview=true&file=1&change=2"));
  assert.equal(key("/changelog"), key("/changelog", "day=2026-12-23&change=added&item=3"));
  assert.notEqual(key("/changelog"), key("/changelog", "date=2026-11-20"));
  assert.notEqual(key("/changes", "preview=true&file=1"), key("/changes", "preview=true&file=2"));
  assert.notEqual(key("/"), key("/sources"));
  assert.notEqual(key("/changes"), key("/changes", "submitted=true"));
  assert.notEqual(key("/changes", "page=1"), key("/changes", "page=2"));
  assert.notEqual(key("/changes", "submitted=true"), key("/changes", "submitted=true&cursor=2"));
  assert.notEqual(key("/", "context=catalog&q=sky"), key("/", "context=mappings&q=sky"));
  assert.notEqual(key("/", "q=sky"), key("/contribute", "q=sky"));
  assert.notEqual(key("/", "q=sky"), key("/", "q=sky&cursor=2"));
  assert.notEqual(key("/", "q=sky"), key("/", "q=sky&filter=one"));
  assert.notEqual(key("/contribute", "filter=one"), key("/contribute", "filter=two"));
});
