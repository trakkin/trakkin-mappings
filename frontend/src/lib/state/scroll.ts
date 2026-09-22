import { preference } from "@trakkin/svelte/preferences";

export function scrollPosition(base: string, name: string) {
  return preference({
    storage: "sessionStorage",
    base,
    name,
    valid: (value): value is number => typeof value === "number" && Number.isFinite(value),
  });
}

export function resultsKey({ searchParams }: URL) {
  return `results:${JSON.stringify([searchParams.get("q") ?? "", searchParams.get("cursor") ?? ""])}`;
}
