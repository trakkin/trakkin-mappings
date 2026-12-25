import { openMapping } from "#/lib/components/catalog/open.ts";
import { entryGroups, groupLines, outline } from "#/lib/components/catalog/outline.ts";
import { itself, locate } from "#/routes/entry/location.ts";
import type { PageLoad } from "./$types";

export const load: PageLoad = async ({ fetch, parent, url }) => {
  if (!url.searchParams.has("mapping")) return {};
  const { details } = await parent();
  const root = outline(details);
  const { selected, part, above } = locate(root, url);
  const groups = selected === itself ? entryGroups(details, root) : part ? groupLines(part, above) : [];
  return { mapping: await openMapping(url, groups, fetch) };
};
