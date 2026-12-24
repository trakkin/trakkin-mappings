<script lang="ts">
import { page } from "$app/state";
import SearchX from "@lucide/svelte/icons/search-x";
import { EmptyState, Notice } from "@trakkin/svelte";
import type { Catalog } from "#/lib/api/generated/client.ts";
import CatalogTable, { type CatalogRow } from "#/lib/components/catalog/CatalogTable.svelte";
import PagedList from "#/lib/components/layout/PagedList.svelte";

type Props = { catalog: Catalog; rows: CatalogRow[]; limit: number; back: string; empty: string };

let { catalog, rows, limit, back, empty }: Props = $props();

const selected = $derived(page.url.searchParams.get("selected") ?? "");
const columns = $derived({
  ...(!page.url.searchParams.has("source") && { source: "Source" }),
  kind: "Type",
  date: "Year",
});
</script>

{#if catalog.error}
  <Notice banner>{catalog.error}</Notice>
{:else}
  {#if !catalog.indexed}
    <Notice
      banner
      tone="warning"
    >
      This server hasn't indexed the mapping repository yet, so no entry shows its mappings.
    </Notice>
  {/if}
  <PagedList
    label="Results pagination"
    count={rows.length}
    {limit}
    total={catalog.total}
    {back}
    next={catalog.next}
    pinned={!!selected}
  >
    {#if rows.length}
      <CatalogTable
        label="Entries"
        {rows}
        {selected}
        {columns}
      />
    {:else}
      <EmptyState
        class="h-full"
        icon={SearchX}
        title={empty}
      />
    {/if}
  </PagedList>
{/if}
