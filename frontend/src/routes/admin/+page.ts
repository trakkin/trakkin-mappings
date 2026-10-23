import { getAdmin } from "$/lib/api/generated/client";
import type { PageLoad } from "$/routes/admin/$types";

export const load: PageLoad = async ({ fetch, url }) => {
  const page = Number(url.searchParams.get("accounts"));
  const pageIndex = Number.isSafeInteger(page) && page > 0 ? page - 1 : 0;
  const search = url.searchParams.get("q")?.trim() ?? "";
  const admin = await getAdmin({ page: pageIndex, q: search || undefined }, { fetch });
  return { ...admin, pageIndex, search };
};
