<script lang="ts">
import { page } from "$app/state";
import { joined } from "@trakkin/svelte/format";
import type { EntryDetails } from "#/lib/api/generated/client.ts";
import Connections from "#/lib/components/catalog/Connections.svelte";
import EntryActions from "#/lib/components/catalog/EntryActions.svelte";
import EntryHeader from "#/lib/components/catalog/EntryHeader.svelte";
import { groupLines, leaves, period, select, type Node } from "#/lib/components/catalog/outline.ts";
import Inspector from "#/lib/components/layout/Inspector.svelte";
import { mayCompose } from "#/lib/state/compose.ts";
import { withParams } from "#/lib/state/location.ts";

type Props = {
  details: EntryDetails;
  root: Node;
  part: Node;
  /** The labels on the way to the part, with its own at the end. */
  above: string[];
  back: string;
  rows: { href: string }[];
  index: number;
};

let { details, root, part, above, back, rows, index }: Props = $props();

const { entry, entries, views } = $derived(details);
const view = $derived(views.find(({ key }) => key === details.view));
const items = $derived(part.children.length ? leaves(part).length : 0);
const compose = $derived(mayCompose() ? { left: select(entry.reference, view, [part]) } : null);
const open = $derived(
  part.children.length
    ? withParams(page.url, { path: above.join("/"), flat: null, page: null, selected: null, mapping: null })
    : undefined,
);
</script>

{#snippet actions()}
  <EntryActions
    {open}
    {compose}
  />
{/snippet}

<Inspector
  title={part.kind}
  {back}
  {rows}
  {index}
  edit={compose}
  actions={open || compose ? actions : undefined}
>
  <EntryHeader
    {entry}
    part={{
      number: part.value.length < 6 ? part.value : "",
      name: part.name,
      within: [root.name, ...above.slice(0, -1)].join(" \u203a "),
      about: joined(part.name !== part.label && part.label, items && `${items} items`, period(part)),
    }}
  />
  <Connections
    groups={groupLines(part)}
    {entries}
  />
</Inspector>
