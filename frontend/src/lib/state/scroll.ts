import type { NavigationTarget } from "$app/navigation";
import type { RouteId } from "$app/types";
import { preference } from "@trakkin/svelte/preferences";
import { searchParams } from "#/lib/state/pagination.ts";

// The parameters that choose what a list shows. Others only open something beside it.
export const lists: Partial<Record<RouteId, readonly string[]>> = {
  "/(explore)": searchParams,
  "/entry": ["reference", "view", "path", "flat", "page"],
  "/contribute/(suggestions)": searchParams,
  "/contribute/partly-mapped": searchParams,
  "/contribute/not-mapped": searchParams,
  "/changes/(draft)": ["page"],
  "/changes/preview": ["file"],
  "/changes/submitted": ["cursor"],
  "/changes/review": ["cursor"],
  "/changelog": ["date"],
};

export function scrollPosition(base: string, name: string) {
  return preference({
    storage: "sessionStorage",
    base,
    name,
    valid: (value): value is number => typeof value === "number" && Number.isFinite(value),
  });
}

export function resultsKey({ route, url }: Pick<NavigationTarget, "route" | "url">) {
  const names = route.id && lists[route.id];
  const query = names ? JSON.stringify(names.map((name) => url.searchParams.get(name) ?? "")) : url.search;
  return `page:${url.pathname}:${query}`;
}
