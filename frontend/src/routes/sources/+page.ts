import { listSources } from "#/lib/api/generated/client.ts";
import type { PageLoad } from "./$types";

export const load: PageLoad = async ({ fetch }) => ({ catalogs: await listSources({ fetch }) });
