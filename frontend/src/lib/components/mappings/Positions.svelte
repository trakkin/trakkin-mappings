<script lang="ts">
import { joined } from "@trakkin/svelte/format";
import type { Aligned, Position } from "#/lib/api/generated/client.ts";
import { written } from "#/lib/components/catalog/outline.ts";
import { formatDate } from "#/lib/format.ts";

type Props = { positions: Aligned[] };

const limit = 5;
const sides = ["left", "right"] as const;

let { positions }: Props = $props();

let open = $state(false);
const long = $derived(positions.length > limit + 1);
const scattered = $derived(
  sides.filter((side) => new Set(positions.flatMap((row) => row[side]?.place.within ?? [])).size > 1),
);

function describe({ title, date }: Position) {
  return title ?? (date ? formatDate(date) : "");
}
</script>

<table class="w-full table-fixed text-meta">
  <tbody>
    {#each long && !open ? positions.slice(0, limit) : positions as row}
      <tr class="border-t border-border-subtle">
        {#each sides as side}
          {const position = $derived(row[side])}
          <td class="px-3 py-1 not-first:border-l not-first:border-border-subtle">
            {#if position}
              {const { within, unit, first, last } = $derived(position.place)}
              <span class="flex min-w-0 gap-2">
                <span class="min-w-6 shrink-0 text-right text-text-muted tabular-nums">
                  {written([scattered.includes(side) ? position.place : { within: "", unit, first, last }])}
                </span>
                <span
                  class="truncate"
                  title={joined(within, describe(position))}
                >
                  {describe(position)}
                </span>
              </span>
            {/if}
          </td>
        {/each}
      </tr>
    {/each}
  </tbody>
</table>
{#if long}
  <button
    type="button"
    aria-expanded={open}
    class="w-full cursor-pointer border-t border-border-subtle px-3 py-1.5 text-left text-meta text-text-secondary hover:bg-white/4 hover:text-text-primary"
    onclick={() => (open = !open)}
  >
    {open ? "Show fewer" : `Show all ${positions.length}`}
  </button>
{/if}
