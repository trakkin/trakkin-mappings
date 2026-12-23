import { getEntity } from "#/lib/api/generated/client.ts";
import { tableParams } from "#/lib/state/pagination.ts";
import type { PageLoad } from "./$types";

export const load: PageLoad = async ({ fetch, url }) => ({
  explore: await getEntity(tableParams(url, "catalog"), { fetch }),
});
