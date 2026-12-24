import { listEntries } from "#/lib/api/generated/client.ts";
import { listQuery, pageLimit } from "#/lib/state/pagination.ts";
import type { LayoutLoad } from "./$types";

export const load: LayoutLoad = async ({ fetch, url }) => {
  const limit = pageLimit(url, "contribute");
  const { unmapped = "any", ...query } = listQuery(url);
  return { limit, catalog: await listEntries({ ...query, unmapped, limit }, { fetch }) };
};
