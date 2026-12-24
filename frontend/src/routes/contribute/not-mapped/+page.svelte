<script lang="ts">
import { page } from "$app/state";
import EntryInspector from "#/lib/components/catalog/EntryInspector.svelte";
import EntryList from "#/lib/components/catalog/EntryList.svelte";
import { entryRows } from "#/lib/components/catalog/rows.ts";
import Search from "#/lib/components/search/Search.svelte";
import { mayCompose } from "#/lib/state/compose.ts";
import { withParams } from "#/lib/state/location.ts";
import Finder from "#/routes/contribute/not-mapped/Finder.svelte";
import type { PageProps as Props } from "./$types";

let { data }: Props = $props();

const rows = $derived(entryRows(data.catalog, page.url));
const back = $derived(withParams(page.url, { selected: null, mapping: null }));
</script>

<Search
  label="Catalog"
  hints={data.catalog.search_hints}
  unmapped
/>
<EntryList
  catalog={data.catalog}
  {rows}
  limit={data.limit}
  {back}
  empty="Everything here is mapped"
/>

{#if data.opened}
  {const { entry } = $derived(data.opened.details)}
  <EntryInspector
    title="Review entry"
    opened={data.opened}
    {back}
    {rows}
  >
    {#if mayCompose()}
      <Finder
        {entry}
        target={page.url.searchParams.get("unmapped")}
      />
    {/if}
  </EntryInspector>
{/if}
