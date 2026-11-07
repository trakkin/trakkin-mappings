import { getChanges } from "$/lib/api/generated/client";
import { tableParams } from "$/lib/state/pagination";
import type { PageLoad } from "$/routes/changes/$types";

export const load: PageLoad = async ({ fetch, url }) => ({
  changes: await getChanges(tableParams(url, url.searchParams.get("submitted") === "true" ? "submitted" : "draft"), {
    fetch,
  }),
});
