import type { NavigationTarget } from "$app/navigation";
import { preference } from "@trakkin/svelte/preferences";

export function scrollPosition(base: string, name: string) {
  return preference({
    storage: "sessionStorage",
    base,
    name,
    valid: (value): value is number => typeof value === "number" && Number.isFinite(value),
  });
}

export function resultsKey({ route, url }: Pick<NavigationTarget, "route" | "url">) {
  const { searchParams } = url;
  const section = route.id === "/entity" || route.id === "/mapping/[id]" ? "/" : route.id;
  if (section === "/changelog") return `page:${url.pathname}:${searchParams.get("date") ?? ""}`;
  if (section !== "/" && section !== "/changes" && section !== "/contribute")
    return `page:${url.pathname}:${searchParams}`;
  const keys =
    section === "/changes"
      ? ["preview", "file", "submitted", "page", "cursor"]
      : section === "/contribute"
        ? ["queue", "q", "filter", "cursor"]
        : ["context", "q", "filter", "cursor"];
  const values = keys.map((key) => {
    const value = searchParams.get(key);
    if (key === "context") return value ?? (route.id === "/entity" ? "catalog" : "mappings");
    if (key === "queue") return value ?? "suggestions";
    return value ?? "";
  });
  return `results:${section}:${JSON.stringify(values)}`;
}
