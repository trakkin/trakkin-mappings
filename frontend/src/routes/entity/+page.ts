import { getEntity } from "$/lib/api/generated/client";
import { tableParams } from "$/lib/state/pagination";
import type { PageLoad } from "$/routes/entity/$types";

export const load: PageLoad = async ({ fetch, url }) => ({
  explore: await getEntity(tableParams(url, "catalog"), { fetch }),
});
