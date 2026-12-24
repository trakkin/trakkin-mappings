import type { ReadonlyURL } from "$app/state";
import type { Catalog } from "#/lib/api/generated/client.ts";
import type { CatalogRow } from "#/lib/components/catalog/CatalogTable.svelte";
import { entryHref } from "#/lib/components/catalog/open.ts";
import { sourceOf } from "#/lib/components/catalog/outline.ts";
import { withParams } from "#/lib/state/location.ts";

export function entryRows({ entries }: Catalog, url: ReadonlyURL): CatalogRow[] {
  return entries.map(({ has_parts, mapped, ...entry }) => ({
    key: entry.reference,
    href: withParams(url, { selected: entry.reference, mapping: null }),
    open: has_parts ? entryHref(entry.reference) : undefined,
    entry,
    name: entry.title || entry.reference,
    source: sourceOf(entry.reference),
    kind: entry.kind,
    date: entry.year,
    mapped: mapped.map((source) => ({ source })),
  }));
}
