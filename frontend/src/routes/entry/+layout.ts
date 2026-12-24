import { error } from "@sveltejs/kit";
import { getEntry } from "#/lib/api/generated/client.ts";
import type { LayoutLoad } from "./$types";

export const load: LayoutLoad = async ({ fetch, url }) => {
  const reference = url.searchParams.get("reference");
  if (!reference) error(404, "Choose an entry to open.");
  const view = url.searchParams.get("view") ?? undefined;
  const compare = url.searchParams.get("compare") ?? undefined;
  return { details: await getEntry({ reference, view, compare }, { fetch }) };
};
