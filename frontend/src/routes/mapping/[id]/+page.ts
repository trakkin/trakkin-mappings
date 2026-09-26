import { getMapping } from "$/lib/api/generated/client";
import { tableParams } from "$/lib/state/pagination";
import type { PageLoad } from "$/routes/mapping/[id]/$types";

export const load: PageLoad = async ({ fetch, url, params }) => ({
  explore: await getMapping(params.id, tableParams(url, "mappings"), { fetch }),
});
