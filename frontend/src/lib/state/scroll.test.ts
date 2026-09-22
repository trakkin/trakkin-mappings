import assert from "node:assert/strict";
import { test } from "node:test";
import { resultsKey } from "$/lib/state/scroll";

test("result positions belong to one page of one search", () => {
  const key = (path: string) => resultsKey(new URL(`https://example.test/preview/video${path}`));
  assert.equal(key("/?q=sky"), key("/?q=sky&limit=10"));
  assert.notEqual(key("/?q=sky"), key("/"));
  assert.notEqual(key("/?q=sky"), key("/?q=sky&cursor=2"));
});
