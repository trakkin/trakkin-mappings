import type { MappingEditorSource, MappingEntry, MappingPosition } from "@trakkin/mapping-editor";
import { getErrorMessage } from "#/lib/api/client.ts";
import {
  editMapping,
  getPositions,
  pickEntries,
  type EditContext,
  type MappingEntry as Listed,
  type MappingPosition as Position,
} from "#/lib/api/generated/client.ts";
import { sourceOf } from "#/lib/components/catalog/outline.ts";
import { formatDate } from "#/lib/format.ts";
import { sourceIcon, sourceItems, sourceName } from "#/lib/state/sources.ts";

async function request<T>(response: Promise<T>) {
  try {
    return await response;
  } catch (cause) {
    throw new Error(getErrorMessage(cause), { cause });
  }
}

export function composeSource(csrf: string, context: EditContext): MappingEditorSource {
  return {
    sources: { label: "Source", all: "All sources", items: sourceItems() },
    search: async (q, signal, source) => (await request(pickEntries({ q, source }, { signal }))).map(editorEntry),
    positions: async (reference, target, cursor, signal) => {
      const params = { reference, target, cursor: cursor ?? undefined };
      const { rows, ...page } = await request(getPositions(params, { signal }));
      return { ...page, rows: rows.map(editorPosition) };
    },
    check: async ({ text, form }, signal) => {
      const result = await request(editMapping({ action: "check", csrf, context, text, form }, { signal }));
      if (!result) throw new Error("The server did not return a check result.");
      return { ...result, entries: editorEntries(result.entries) };
    },
  };
}

export function editorEntries(entries: Record<string, Listed>) {
  return Object.fromEntries(Object.entries(entries).map(([reference, entry]) => [reference, editorEntry(entry)]));
}

function editorEntry({ entry, parts }: Listed): MappingEntry {
  const source = sourceOf(entry.reference);
  return {
    reference: entry.reference,
    title: entry.title,
    detail: about(entry.kind, entry.year),
    source: { name: sourceName(source), icon: sourceIcon(source) ?? null },
    image: entry.image,
    link: entry.source_url,
    parts,
  };
}

function editorPosition({ title, date, minutes, ...position }: Position): MappingPosition {
  return {
    ...position,
    detail: title ?? "",
    note: about(date && formatDate(date), minutes && `${minutes} min`),
  };
}

function about(...parts: unknown[]) {
  return parts.filter(Boolean).join(" \u00b7 ");
}
