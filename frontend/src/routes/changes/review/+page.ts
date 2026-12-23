import { getSubmission } from "#/lib/api/generated/client.ts";
import type { PageLoad } from "./$types";

export const load: PageLoad = async ({ fetch, url }) => ({
  submission: await getSubmission(Object.fromEntries(url.searchParams), { fetch }),
});
