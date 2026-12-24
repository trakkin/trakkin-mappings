import { getSuggestion } from "#/lib/api/generated/client.ts";
import type { PageLoad } from "./$types";

export const load: PageLoad = async ({ fetch, parent, url }) => {
  const selected = url.searchParams.get("selected");
  if (!selected) return {};
  const { suggestions } = await parent();
  const pair = suggestions.pairs.find(({ proposals }) => proposals[0] === selected);
  if (!pair) return {};
  return { opened: { pair, suggestion: await getSuggestion({ proposals: pair.proposals.join(",") }, { fetch }) } };
};
