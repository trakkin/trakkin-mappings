<script lang="ts">
import type { Explore } from "$/lib/api/generated/client";
import Correspondence from "$/lib/components/catalog/Correspondence.svelte";
import EntryDetails from "$/lib/components/catalog/EntryDetails.svelte";
import Inspector from "$/lib/components/catalog/Inspector.svelte";
import Results from "$/lib/components/catalog/Results.svelte";
import Search from "$/lib/components/search/Search.svelte";
import { resolve } from "$app/paths";
import { Button, Notice, PageFrame, Tabs } from "@trakkin/svelte";

type Props = { view: Explore };

let { view }: Props = $props();

const catalog = $derived(view.context === "catalog");
const mappings = resolve("/");
const entries = resolve("/?context=catalog");
const base = $derived(catalog ? entries : mappings);
const entity = $derived(view.inspector.entity);
const mapping = $derived(view.inspector.mapping);

function coverage(key: string) {
  return view.coverage ? (view.coverage[key] ?? "None") : view.visible ? "Unavailable" : "Not indexed";
}
</script>

<PageFrame
  title="Explore"
  documentTitle={`Explore ${view.context}`}
>
  <Tabs.Navigation
    label="Explore"
    current={base}
    items={[
      { label: "Mappings", href: mappings },
      { label: "Catalog", href: entries },
    ]}
  >
    <Search
      label={catalog ? "Catalog" : "Mappings"}
      {base}
    />
  </Tabs.Navigation>
  {#if view.error}
    <Notice banner>{view.error}</Notice>
  {:else}
    <Results
      rows={view.rows}
      total={view.total}
      selected={view.selected}
      back={view.back}
      next={view.next}
      {catalog}
      coverage={catalog ? coverage : undefined}
      empty={!catalog && !view.visible ? "No indexed corpus" : "No results"}
    />
  {/if}
</PageFrame>

{#if entity || mapping}
  {#key view}
    <Inspector
      title={entity ? "Catalog entry" : "Mapping"}
      back={view.back}
      rows={view.rows}
      index={view.rows.findIndex((row) => row.key === view.selected)}
    >
      {#if entity}
        <EntryDetails {entity} />
      {:else if mapping}
        <Correspondence view={mapping} />
      {/if}
      {#snippet actions()}
        <Button href={view.back}>Back to results</Button>
      {/snippet}
    </Inspector>
  {/key}
{/if}
