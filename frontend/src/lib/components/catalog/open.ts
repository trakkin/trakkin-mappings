import { resolve } from "$app/paths";
import { getEntry, getMappings, type EntryDetails, type Mapping } from "#/lib/api/generated/client.ts";
import { entryGroups, outline, type Group, type Line } from "#/lib/components/catalog/outline.ts";

type Fetch = typeof fetch;

export type OpenedMapping = { line: Line; mappings: Mapping[] };

export type OpenedEntry = { details: EntryDetails; mapping?: OpenedMapping };

const mostMappings = 50;

export function entryHref(reference: string) {
  return resolve("entry") + "?" + new URLSearchParams({ reference });
}

export async function openEntry(url: URL, fetch: Fetch): Promise<OpenedEntry | undefined> {
  const reference = url.searchParams.get("selected");
  if (!reference) return;
  const details = await getEntry({ reference }, { fetch });
  return { details, mapping: await openMapping(url, entryGroups(details, outline(details)), fetch) };
}

export async function openMapping(url: URL, groups: Group[], fetch: Fetch): Promise<OpenedMapping | undefined> {
  const to = url.searchParams.get("mapping");
  const line = groups.flatMap(({ lines }) => lines).find((line) => line.to === to);
  if (!line) return;
  const ids = line.mappings.slice(0, mostMappings).join(",");
  return { line, mappings: ids ? await getMappings({ ids }, { fetch }) : [] };
}
