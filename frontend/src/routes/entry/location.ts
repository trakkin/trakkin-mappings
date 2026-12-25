import type { ReadonlyURL } from "$app/state";
import { follow, type Node } from "#/lib/components/catalog/outline.ts";

/** Selects the entry itself instead of one of its parts. */
export const itself = "*";

export function locate(root: Node, url: ReadonlyURL) {
  const selected = url.searchParams.get("selected") ?? "";
  const steps = [root, ...follow(root, url.searchParams.get("path") ?? "")];
  const current = steps.at(-1)!;
  const inside = selected && selected !== itself ? follow(current, selected) : [];
  const part = inside.at(-1);
  const above = [...steps.slice(1), ...inside].map(({ label }) => label);
  return { steps, current, selected, part, above };
}
