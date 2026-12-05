import { getQueue } from "$/lib/api/generated/client";
import { tableParams } from "$/lib/state/pagination";
import type { PageLoad } from "$/routes/contribute/$types";

export const load: PageLoad = async ({ fetch, url }) => ({
  queue: await getQueue(tableParams(url, url.searchParams.get("queue") === "unmapped" ? "catalog" : "mappings"), {
    fetch,
  }),
});
