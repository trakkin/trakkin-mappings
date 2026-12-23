import { explore } from "#/lib/api/generated/client.ts";
import { tableParams } from "#/lib/state/pagination.ts";
import type { PageLoad } from "./$types";

export const load: PageLoad = async ({ fetch, url }) => ({
  explore: await explore(tableParams(url, url.searchParams.get("context") === "catalog" ? "catalog" : "mappings"), {
    fetch,
  }),
});
