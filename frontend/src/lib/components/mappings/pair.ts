import type { Entry } from "#/lib/api/generated/client.ts";

export type Side = { entry: Entry; detail?: string; additional?: number };

export function sideDetail({ entry, detail }: Side) {
  return detail || [entry.kind, entry.year].filter(Boolean).join(" \u00b7 ");
}
