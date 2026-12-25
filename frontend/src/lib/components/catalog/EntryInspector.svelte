<script lang="ts">
import type { Snippet } from "svelte";
import EntryActions from "#/lib/components/catalog/EntryActions.svelte";
import EntryPanel from "#/lib/components/catalog/EntryPanel.svelte";
import { entryHref, type OpenedEntry } from "#/lib/components/catalog/open.ts";
import Inspector from "#/lib/components/layout/Inspector.svelte";
import MappingInspector from "#/lib/components/mappings/MappingInspector.svelte";
import { mayCompose } from "#/lib/state/compose.ts";

type Props = {
  title: string;
  opened: OpenedEntry;
  back: string;
  /** The list the entry is in. Without it, the entry is already open. */
  rows?: { key: string; href: string }[];
  children?: Snippet;
};

let { title, opened, back, rows, children }: Props = $props();

const { details, mapping } = $derived(opened);
const index = $derived(rows?.findIndex(({ key }) => key === details.entry.reference));
const open = $derived(rows && details.parts.length ? entryHref(details.entry.reference) : undefined);
const compose = $derived(mayCompose() && !details.problem ? { left: details.entry.reference } : null);
</script>

{#snippet actions()}
  <EntryActions
    {open}
    {compose}
  />
{/snippet}

{#if mapping}
  <MappingInspector
    entry={details.entry}
    to={details.entries[mapping.line.to]}
    {mapping}
  />
{:else}
  {#key details.entry.reference}
    <Inspector
      {title}
      {back}
      {rows}
      {index}
      edit={compose}
      actions={open || compose ? actions : undefined}
    >
      <EntryPanel
        {details}
        {children}
      />
    </Inspector>
  {/key}
{/if}
