<script lang="ts">
import FileDiff from "@lucide/svelte/icons/file-diff";
import Layers from "@lucide/svelte/icons/layers";
import { SectionHeading } from "@trakkin/svelte";
import type { Change, ChangedMapping } from "#/lib/api/generated/client.ts";
import PairHeader from "#/lib/components/mappings/PairHeader.svelte";

type Props = { mapping: ChangedMapping; change: Change };

const labels = { added: "New", updated: "Updated", removed: "Removed" } satisfies Record<Change, string>;

let { mapping, change }: Props = $props();

const largest = $derived(Math.max(...mapping.coverage.map(({ linked }) => linked)));
</script>

<PairHeader
  left={[mapping.pair.left]}
  right={[mapping.pair.right]}
  operator={mapping.pair.operator}
  label={labels[change]}
  relation={mapping.relation}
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
    <p class="text-label text-text-secondary first-letter:uppercase">{mapping.detail}</p>
  </section>
{/if}
<section class="space-y-2">
  <SectionHeading
    level={3}
    icon={FileDiff}
  >
    What changed
  </SectionHeading>
  <div
    class="overflow-hidden rounded-control border border-border-subtle bg-surface-canvas py-1 font-mono text-label text-text-secondary"
  >
    {#each mapping.added as statement}
      <p class="flex gap-2 bg-success/10 px-2.5 py-0.5">
        <span class="text-success">+</span><span class="wrap-anywhere">{statement}</span>
      </p>
    {/each}
    {#each mapping.removed as statement}
      <p class="flex gap-2 bg-danger/10 px-2.5 py-0.5">
        <span class="text-danger">&minus;</span><span class="wrap-anywhere">{statement}</span>
      </p>
    {/each}
  </div>
</section>
