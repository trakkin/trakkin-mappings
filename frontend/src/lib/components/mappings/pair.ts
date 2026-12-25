import { joined } from "@trakkin/svelte/format";
import type { Entry, MappedEntry, Pair } from "#/lib/api/generated/client.ts";
import { written } from "#/lib/components/catalog/outline.ts";

export type Side = { entry: Entry; detail?: string };

export function sideDetail({ entry, detail }: Side) {
  return detail || joined(entry.kind, entry.year);
}

/** Writes the positions on both sides, unless the mapping has none at all. */
export function describe({ left, right }: Pair) {
  const positioned = [...left, ...right].some(({ places }) => places.length);
  const side = (entries: MappedEntry[]): Side[] =>
    entries.map(({ entry, places }) => ({ entry, detail: positioned ? written(places) : undefined }));
  return { left: side(left), right: side(right) };
}
