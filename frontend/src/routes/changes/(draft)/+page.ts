import { getDraftChange } from "#/lib/api/generated/client.ts";
import type { PageLoad } from "./$types";

export const load: PageLoad = async ({ fetch, parent, url }) => {
  const key = url.searchParams.get("selected");
  const { draft } = await parent();
  if (!key || !draft.changes.some((change) => change.key === key)) return {};
  return { opened: await getDraftChange({ key }, { fetch }) };
};
