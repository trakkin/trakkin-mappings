<script lang="ts">
import type { RowContent } from "$/lib/api/generated/client";
import MappingOperator from "$/lib/components/catalog/MappingOperator.svelte";
import Reference from "$/lib/components/catalog/Reference.svelte";

type Props = { content: RowContent; detail?: string };

let { content, detail }: Props = $props();
</script>

<div class="group/result @container min-w-0">
  {#if "pair" in content}
    <div
      class="grid items-center gap-1 @lg:grid-cols-[minmax(0,1fr)_5rem_minmax(0,1fr)] @lg:gap-2 @3xl:grid-cols-[minmax(0,1fr)_7rem_minmax(0,1fr)]"
    >
      <Reference {...content.pair.left} />
      <div class="flex items-center gap-x-2 @lg:flex-col @lg:text-center">
        <MappingOperator value={content.pair.operator} />
        {#if detail}<span class="min-w-0 text-meta wrap-anywhere text-text-muted">{detail}</span>{/if}
      </div>
      <Reference {...content.pair.right} />
    </div>
  {:else}
    <pre class="text-label">{content.raw}</pre>
    {#if detail}<p class="wrap-anywhere text-meta text-text-muted">{detail}</p>{/if}
  {/if}
</div>
