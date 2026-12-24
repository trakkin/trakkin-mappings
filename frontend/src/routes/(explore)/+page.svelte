<script lang="ts">
import { afterNavigate } from "$app/navigation";
import { page } from "$app/state";
import { PageFrame } from "@trakkin/svelte";
import EntryInspector from "#/lib/components/catalog/EntryInspector.svelte";
import EntryList from "#/lib/components/catalog/EntryList.svelte";
import { entryRows } from "#/lib/components/catalog/rows.ts";
import Search from "#/lib/components/search/Search.svelte";
import { latestSearch } from "#/lib/state/explore.ts";
import { withParams } from "#/lib/state/location.ts";
import type { PageProps as Props } from "./$types";

let { data }: Props = $props();

const rows = $derived(entryRows(data.catalog, page.url));
const back = $derived(withParams(page.url, { selected: null, mapping: null }));

afterNavigate(({ to }) => {
  if (to) latestSearch.write(to.url.pathname + to.url.search);
});
</script>

<PageFrame title="Explore">
  <Search
    label="Catalog"
    hints={data.catalog.search_hints}
  />
  <EntryList
    catalog={data.catalog}
    {rows}
    limit={data.limit}
    {back}
    empty="No results"
  />
</PageFrame>

{#if data.opened}
  <EntryInspector
    title="Catalog entry"
    opened={data.opened}
    {back}
    {rows}
  />
{/if}
