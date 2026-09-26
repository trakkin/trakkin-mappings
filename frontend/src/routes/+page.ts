import { explore } from "$/lib/api/generated/client";
import { tableParams } from "$/lib/state/pagination";
import type { PageLoad } from "$/routes/$types";

export const load: PageLoad = async ({ fetch, url }) => ({
  explore: await explore(tableParams(url, url.searchParams.get("context") === "catalog" ? "catalog" : "mappings"), {
    fetch,
  }),
});
