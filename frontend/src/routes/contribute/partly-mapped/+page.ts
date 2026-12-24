import { getEntry } from "#/lib/api/generated/client.ts";
import type { PageLoad } from "./$types";

export const load: PageLoad = async ({ fetch, parent, url }) => {
  const selected = url.searchParams.get("selected");
  if (!selected) return {};
  const { partlyMapped } = await parent();
  const pair = partlyMapped.pairs.find(({ version }) => version === selected);
  if (!pair) return {};
  const [left, right] = await Promise.all(
    [pair.left, pair.right].map(({ entry, view }) => getEntry({ reference: entry.reference, view }, { fetch })),
  );
  return { opened: { pair, left, right } };
};
