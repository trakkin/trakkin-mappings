<script lang="ts">
import type { Explore } from "$/lib/api/generated/client";
import Correspondence from "$/lib/components/catalog/Correspondence.svelte";
import Inspector from "$/lib/components/catalog/Inspector.svelte";
import Results from "$/lib/components/catalog/Results.svelte";
import Search from "$/lib/components/search/Search.svelte";
import { Button, Notice, PageFrame } from "@trakkin/svelte";

type Props = { view: Explore };

let { view }: Props = $props();
</script>

<PageFrame
  title="Explore"
  documentTitle="Explore mappings"
>
  {#snippet actions()}<Search />{/snippet}
  {#if view.error}
    <Notice banner>{view.error}</Notice>
  {:else}
    <Results
      rows={view.rows}
      total={view.total}
      selected={view.selected}
      back={view.back}
      next={view.next}
      empty={view.visible ? "No results" : "No indexed corpus"}
    />
  {/if}
</PageFrame>

{#if view.mapping}
  {#key view}
    <Inspector
      title="Mapping"
      back={view.back}
      rows={view.rows}
      index={view.rows.findIndex((row) => row.key === view.selected)}
    >
      <Correspondence view={view.mapping} />
      {#snippet actions()}
        <Button href={view.back}>Back to results</Button>
      {/snippet}
    </Inspector>
  {/key}
{/if}
