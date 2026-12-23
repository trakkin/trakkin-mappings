import { getMapping } from "#/lib/api/generated/client.ts";
import { tableParams } from "#/lib/state/pagination.ts";
import type { PageLoad } from "./$types";

export const load: PageLoad = async ({ fetch, url, params }) => ({
  explore: await getMapping(params.id, tableParams(url, "mappings"), { fetch }),
});
