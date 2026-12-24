import { listEntries } from "#/lib/api/generated/client.ts";
import { listQuery, pageLimit } from "#/lib/state/pagination.ts";
import type { LayoutLoad } from "./$types";

export const load: LayoutLoad = async ({ fetch, url }) => {
  const limit = pageLimit(url, "explore");
  return { limit, catalog: await listEntries({ ...listQuery(url), limit }, { fetch }) };
};
