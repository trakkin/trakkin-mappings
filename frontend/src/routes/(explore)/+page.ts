import { openEntry } from "#/lib/components/catalog/open.ts";
import type { PageLoad } from "./$types";

export const load: PageLoad = async ({ fetch, url }) => ({ opened: await openEntry(url, fetch) });
