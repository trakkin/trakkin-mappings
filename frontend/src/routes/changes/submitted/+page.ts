import { loadSubmissions } from "#/routes/changes/submission.ts";
import type { PageLoad } from "./$types";

export const load: PageLoad = ({ fetch, url }) => loadSubmissions(url, fetch, false);
