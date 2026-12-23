import { getQueue } from "#/lib/api/generated/client.ts";
import { tableParams } from "#/lib/state/pagination.ts";
import type { PageLoad } from "./$types";

export const load: PageLoad = async ({ fetch, url }) => ({
  queue: await getQueue(tableParams(url, url.searchParams.get("queue") === "unmapped" ? "catalog" : "mappings"), {
    fetch,
  }),
});
