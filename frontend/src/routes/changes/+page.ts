import { getChanges } from "#/lib/api/generated/client.ts";
import { pageLimit } from "#/lib/state/pagination.ts";
import type { PageLoad } from "./$types";

export const load: PageLoad = async ({ fetch, url }) => {
  const limit = pageLimit(url, url.searchParams.get("submitted") === "true" ? "submitted" : "draft");
  return { limit, changes: await getChanges({ ...Object.fromEntries(url.searchParams), limit }, { fetch }) };
};
