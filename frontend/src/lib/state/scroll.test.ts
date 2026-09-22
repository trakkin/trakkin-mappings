import assert from "node:assert/strict";
import { test } from "node:test";
import { resultsKey } from "$/lib/state/scroll";

test("result positions follow the inspector across deployment paths", () => {
  const key = (path: string) => resultsKey(new URL(`https://example.test/preview/video${path}`));
  assert.equal(key("/?q=sky"), key("/mapping/1?revision=a&q=sky"));
  assert.notEqual(key("/?q=sky"), key("/"));
  assert.notEqual(key("/?q=sky"), key("/?q=sky&cursor=2"));
});
