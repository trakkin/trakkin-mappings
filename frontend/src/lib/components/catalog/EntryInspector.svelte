<script lang="ts">
import { page } from "$app/state";
import FolderOpen from "@lucide/svelte/icons/folder-open";
import Plus from "@lucide/svelte/icons/plus";
import { Button } from "@trakkin/svelte";
import type { Snippet } from "svelte";
import EntryPanel from "#/lib/components/catalog/EntryPanel.svelte";
import { entryHref, type OpenedEntry } from "#/lib/components/catalog/open.ts";
import Inspector from "#/lib/components/layout/Inspector.svelte";
import MappingInspector from "#/lib/components/mappings/MappingInspector.svelte";
import { composeLink, mayCompose } from "#/lib/state/compose.ts";
import { withParams } from "#/lib/state/location.ts";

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
const index = $derived(rows?.findIndex(({ key }) => key === details.entry.reference) ?? -1);
const open = $derived(rows && details.parts.length ? entryHref(details.entry.reference) : undefined);
const compose = $derived(mayCompose() ? details.compose : null);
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
      rows={rows ?? []}
      {index}
      edit={compose}
      actions={open || compose ? actions : undefined}
    >
      <EntryPanel
        {details}
        href={(to) => withParams(page.url, { mapping: to })}
        {children}
      />
    </Inspector>
  {/key}
{/if}
