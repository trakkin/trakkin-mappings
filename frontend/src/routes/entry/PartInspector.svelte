<script lang="ts">
import { page } from "$app/state";
import FolderOpen from "@lucide/svelte/icons/folder-open";
import Plus from "@lucide/svelte/icons/plus";
import { Button } from "@trakkin/svelte";
import type { EntryDetails } from "#/lib/api/generated/client.ts";
import Connections from "#/lib/components/catalog/Connections.svelte";
import EntryHeader from "#/lib/components/catalog/EntryHeader.svelte";
import { groupLines, kindOf, leaves, period, select, type Node } from "#/lib/components/catalog/outline.ts";
import Inspector from "#/lib/components/layout/Inspector.svelte";
import { composeLink, mayCompose } from "#/lib/state/compose.ts";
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
  {#if open}
    <Button
      icon={FolderOpen}
      href={open}
    >
      Open
    </Button>
  {/if}
  {#if compose}
    <Button
      {...composeLink(compose)}
      icon={Plus}
      variant="primary"
    >
      New mapping
    </Button>
  {/if}
{/snippet}

<Inspector
  title={kindOf(part)}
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
      about: [part.name !== part.label && part.label, items && `${items} items`, period(part)]
        .filter(Boolean)
        .join(" \u00b7 "),
    }}
  />
  <Connections
    groups={groupLines(part)}
    {entries}
    href={(to) => withParams(page.url, { mapping: to })}
  />
</Inspector>
