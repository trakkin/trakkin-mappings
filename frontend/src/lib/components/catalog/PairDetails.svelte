<script lang="ts">
import { resolve } from "$app/paths";
import ArrowRight from "@lucide/svelte/icons/arrow-right";
import { MappingOperator } from "@trakkin/mapping-editor";
import { Panel } from "@trakkin/svelte";
import type { Correspondence, Pair } from "#/lib/api/generated/client.ts";
import Media from "#/lib/components/catalog/Media.svelte";

type Props = { pair: Pair | Correspondence; label: string; relation?: string };

let { pair, label, relation }: Props = $props();
</script>

<Panel class="divide-y divide-border-subtle overflow-hidden">
  <div class="flex flex-wrap items-center gap-2 bg-white/2 px-3 py-2.5">
    <MappingOperator value={pair.operator} />
    {#if relation}<strong class="font-semibold">{relation}</strong>{/if}
    <span class="ml-auto text-meta text-text-muted">{label}</span>
  </div>
  {#each [pair.left, pair.right] as side, i}
    {const selections = $derived(Array.isArray(side) ? side : [side])}
    <section class="space-y-2 p-3">
      <h3 class="text-meta font-medium text-text-muted">
        {i ? "Right" : "Left"}
        {#if "structural" in pair && pair.structural}
          &middot; {i ? pair.right_mode : pair.left_mode}{/if}
      </h3>
      {#each selections as { media, detail, additional }}
        <div class="space-y-2 not-first-of-type:border-t not-first-of-type:pt-3">
          <Media
            {media}
            {additional}
            expanded
          />
          <div class="flex flex-wrap items-center gap-2 text-meta">
            {#if detail}<p class="min-w-0 wrap-anywhere text-text-secondary">{detail}</p>{/if}
            <a
              href={resolve("entity") + "?" + new URLSearchParams({ reference: media.reference })}
              class="ml-auto inline-flex shrink-0 items-center gap-1 font-medium text-accent hover:underline"
            >
              Inspect entry <ArrowRight
                size={13}
                aria-hidden="true"
              />
            </a>
          </div>
        </div>
      {/each}
    </section>
  {/each}
</Panel>
