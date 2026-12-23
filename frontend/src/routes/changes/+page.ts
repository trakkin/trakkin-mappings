import { getChanges } from "#/lib/api/generated/client.ts";
import { tableParams } from "#/lib/state/pagination.ts";
import type { PageLoad } from "./$types";

export const load: PageLoad = async ({ fetch, url }) => ({
  changes: await getChanges(tableParams(url, url.searchParams.get("submitted") === "true" ? "submitted" : "draft"), {
    fetch,
  }),
});
