import { getSubmission } from "$/lib/api/generated/client";
import type { PageLoad } from "$/routes/changes/review/$types";

export const load: PageLoad = async ({ fetch, url }) => ({
  submission: await getSubmission(Object.fromEntries(url.searchParams), { fetch }),
});
