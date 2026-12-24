import { getDraft } from "#/lib/api/generated/client.ts";
import { pageLimit } from "#/lib/state/pagination.ts";
import type { LayoutLoad } from "./$types";

export const load: LayoutLoad = async ({ fetch, url }) => ({
  limit: pageLimit(url, "draft"),
  draft: await getDraft({ fetch }),
});
