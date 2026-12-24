<script lang="ts">
import FileDiff from "@lucide/svelte/icons/file-diff";
import Layers from "@lucide/svelte/icons/layers";
import { SectionHeading } from "@trakkin/svelte";
import type { Change, ChangedMapping } from "#/lib/api/generated/client.ts";
import { written } from "#/lib/components/catalog/outline.ts";
import ChangedRecords from "#/lib/components/mappings/ChangedRecords.svelte";
import { describe } from "#/lib/components/mappings/pair.ts";
import PairHeader from "#/lib/components/mappings/PairHeader.svelte";

type Props = { mapping: ChangedMapping; change: Change };

let { mapping, change }: Props = $props();

const largest = $derived(Math.max(...mapping.coverage.map(({ linked }) => linked)));
</script>

<PairHeader
  {...describe(mapping.pair)}
  operator={mapping.pair.operator}
  relation={mapping.pair.relation}
  {change}
/>
{#if mapping.coverage.length > 1}
  <section class="space-y-3">
    <SectionHeading
      level={3}
      icon={Layers}
    >
      Coverage
    </SectionHeading>
    <div
      aria-hidden="true"
      class="flex h-16 items-end gap-0.5"
    >
      {#each mapping.coverage as { label, linked, added }}
        <div
          title={`${label}: ${linked.toLocaleString()} linked, ${added.toLocaleString()} new`}
          class="flex max-w-5 min-w-0 flex-1 flex-col justify-end gap-px"
          style:height={`${(100 * linked) / largest}%`}
        >
          {#if added}
            <span
              class="min-h-0.5 rounded-xs bg-accent"
              style:flex={added}
            ></span>
          {/if}
          {#if linked > added}
            <span
              class="min-h-0.5 rounded-xs bg-white/12"
              style:flex={linked - added}
            ></span>
          {/if}
        </div>
      {/each}
    </div>
    {#if mapping.places.length}
      <p class="text-label text-text-secondary">{written(mapping.places)}</p>
    {/if}
  </section>
{/if}
<section class="space-y-2">
  <SectionHeading
    level={3}
    icon={FileDiff}
  >
    What changed
  </SectionHeading>
  <ChangedRecords
    removed={mapping.removed}
    added={mapping.added}
  />
</section>
