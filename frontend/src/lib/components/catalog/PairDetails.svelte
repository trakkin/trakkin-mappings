<script lang="ts">
import type { Correspondence } from "$/lib/api/generated/client";
import MappingOperator from "$/lib/components/catalog/MappingOperator.svelte";
import Reference from "$/lib/components/catalog/Reference.svelte";
import { Panel } from "@trakkin/svelte";

type Props = { pair: Correspondence };

let { pair }: Props = $props();
</script>

<Panel class="divide-y divide-border-subtle overflow-hidden">
  <div class="flex flex-wrap items-center gap-2 bg-white/2 px-3 py-2.5">
    <MappingOperator value={pair.operator} />
    <strong class="font-semibold">{pair.relation}</strong>
    <span class="ml-auto text-meta text-text-muted">Reviewed assertion</span>
  </div>
  {#each [pair.left, pair.right] as side, i}
    <section class="space-y-2 p-3">
      <h3 class="text-meta font-medium text-text-muted">
        {i ? "Right" : "Left"}
        {#if pair.structural}
          &middot; {i ? pair.right_mode : pair.left_mode}{/if}
      </h3>
      {#each side as { reference, detail, additional }}
        <div class="space-y-2 not-first-of-type:border-t not-first-of-type:pt-3">
          <Reference
            {reference}
            {additional}
            expanded
          />
          {#if detail}<p class="min-w-0 wrap-anywhere text-meta text-text-secondary">{detail}</p>{/if}
        </div>
      {/each}
    </section>
  {/each}
</Panel>
