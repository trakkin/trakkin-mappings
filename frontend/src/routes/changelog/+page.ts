import { redirect } from "@sveltejs/kit";
import { getChangelog } from "#/lib/api/generated/client.ts";
import type { PageLoad } from "./$types";

export const load: PageLoad = async ({ fetch, untrack, url }) => {
  const date = url.searchParams.get("date") ?? undefined;
  const changelog = await getChangelog({ date }, { fetch });
  const day = untrack(() => url.searchParams.get("day"));
  if (day && !date && !changelog.days.some((listed) => listed.day === day))
    redirect(307, `${url.pathname}${url.search}&date=${day}`);
  return changelog;
};
