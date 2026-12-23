import { listSources } from "#/lib/api/generated/client.ts";
import type { PageLoad } from "./$types";

export const load: PageLoad = ({ fetch }) => listSources({ fetch });
