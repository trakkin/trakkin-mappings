import type { ReadonlyURL } from "$app/state";
import type { EntryDetails } from "#/lib/api/generated/client.ts";
import { follow, outline } from "#/lib/components/catalog/outline.ts";

/** Selects the entry itself instead of one of its parts. */
export const itself = "*";

export function locate(details: EntryDetails, url: ReadonlyURL) {
  const selected = url.searchParams.get("selected") ?? "";
  const root = outline(details);
  const steps = [root, ...follow(root, url.searchParams.get("path") ?? "")];
  const current = steps.at(-1)!;
  const inside = selected && selected !== itself ? follow(current, selected) : [];
  const part = inside.at(-1);
  const above = [...steps.slice(1), ...inside].map(({ label }) => label);
  return { root, steps, current, selected, part, above };
}
