<script lang="ts">
import { resolve } from "$app/paths";
import Pencil from "@lucide/svelte/icons/pencil";
import Plus from "@lucide/svelte/icons/plus";
import { Button, Notice, PageFrame, Tabs } from "@trakkin/svelte";
import type { Explore, Session } from "#/lib/api/generated/client.ts";
import Correspondence from "#/lib/components/catalog/Correspondence.svelte";
import EntryDetails from "#/lib/components/catalog/EntryDetails.svelte";
import Inspector from "#/lib/components/catalog/Inspector.svelte";
import Results from "#/lib/components/catalog/Results.svelte";
import Search from "#/lib/components/search/Search.svelte";
import { composeLink } from "#/lib/state/compose.ts";

type Props = { view: Explore; session: Session };

let { view, session }: Props = $props();

const catalog = $derived(view.context === "catalog");
const mappings = resolve("/");
const entries = resolve("?context=catalog");
const base = $derived(catalog ? entries : mappings);
const entity = $derived(view.inspector.entity);
const mapping = $derived(view.inspector.mapping);
const edit = $derived(session.account || session.sign_in ? (entity?.compose ?? mapping?.edit) : null);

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
      hints={view.search_hints}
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
      {edit}
    >
      {#if entity}
        <EntryDetails {entity} />
      {:else if mapping}
        <Correspondence view={mapping} />
      {/if}
      {#snippet actions()}
        {#if edit}
          <Button
            {...composeLink(edit)}
            icon={entity ? Plus : Pencil}
            variant="primary"
          >
            {entity ? "New mapping" : "Edit mapping"}
          </Button>
        {:else}
          <Button href={view.back}>Back to results</Button>
        {/if}
      {/snippet}
    </Inspector>
  {/key}
{/if}
