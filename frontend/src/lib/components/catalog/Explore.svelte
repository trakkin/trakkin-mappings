<script lang="ts">
import type { Explore } from "$/lib/api/generated/client";
import Results from "$/lib/components/catalog/Results.svelte";
import Search from "$/lib/components/search/Search.svelte";
import { Notice, PageFrame } from "@trakkin/svelte";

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
      back={view.back}
      next={view.next}
      empty={view.visible ? "No results" : "No indexed corpus"}
    />
  {/if}
</PageFrame>
