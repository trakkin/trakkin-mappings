import { listSources } from "$/lib/api/generated/client";
import type { PageLoad } from "$/routes/sources/$types";

export const load: PageLoad = ({ fetch }) => listSources({ fetch });
