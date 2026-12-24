<script lang="ts">
import { page } from "$app/state";
import { Button, Panel } from "@trakkin/svelte";
import type { FileDiff, Line } from "#/lib/api/generated/client.ts";
import { withParams } from "#/lib/state/location.ts";

type Props = { files: FileDiff[]; split: boolean };

let { files, split }: Props = $props();

function pairs(group: Line[]) {
  const left = group.filter((line) => line.old !== null);
  const right = group.filter((line) => line.new !== null);
  return Array.from({ length: Math.max(left.length, right.length) }, (_, i) => [left[i], right[i]]);
}
</script>

{#snippet line(row: Line | undefined, numbers: (number | null | undefined)[])}
  <div
    class={[
      "flex min-w-0 gap-2 px-2",
      row?.old === null && "bg-success/10",
      row?.new === null && "bg-danger/10",
      !row && "bg-white/2",
    ]}
  >
    {#if row}
      {#each numbers as number}
        <span class="w-8 shrink-0 text-right text-text-muted tabular-nums select-none">{number}</span>
      {/each}
      <span class="w-2 shrink-0 select-none">{row.old === null ? "+" : row.new === null ? "\u2212" : ""}</span>
      <span class="min-w-0 wrap-anywhere whitespace-pre-wrap">
        {#if row.highlight}{row.text.slice(0, row.highlight.start)}<mark class="bg-white/15 text-text-primary">
            {row.text.slice(row.highlight.start, row.highlight.end)}
          </mark>{row.text.slice(row.highlight.end)}{:else}{row.text}{/if}
        {#if row.missing_newline}<span class="text-text-muted">(No newline)</span>{/if}
      </span>
    {/if}
  </div>
{/snippet}

{#each files as { index, path, status, stats, hunks } (index)}
  <Panel
    id={`file-${index}`}
    class="overflow-hidden"
  >
    <details open>
      <summary
        class="flex cursor-pointer list-none items-center gap-3 bg-white/2 px-3 py-2 text-label [&::-webkit-details-marker]:hidden"
      >
        <span class="min-w-0 flex-1 font-medium wrap-anywhere">{path}</span>
        <span class="text-meta text-text-muted">{status}</span>
        <span class="text-meta tabular-nums">
          <span class="text-success">+{stats.additions}</span>
          <span class="text-danger">&minus;{stats.deletions}</span>
        </span>
      </summary>
      {#if hunks}
        <div class="overflow-x-auto font-mono text-meta">
          <div class={split ? "min-w-2xl" : ""}>
            {#each hunks as { header, groups }}
              <p class="bg-info/10 px-3 py-1 text-info">{header}</p>
              {#each groups as group}
                {#if split}
                  {#each pairs(group) as [left, right]}
                    <div class="grid grid-cols-2">
                      {@render line(left, [left?.old])}{@render line(right, [right?.new])}
                    </div>
                  {/each}
                {:else}
                  {#each group as row}{@render line(row, [row.old, row.new])}{/each}
                {/if}
              {/each}
            {/each}
          </div>
        </div>
      {:else}
        <div class="flex items-center justify-between gap-3 border-t border-border-subtle px-3 py-2">
          <p class="text-label text-text-muted">This file has too many changes to show at once.</p>
          <Button
            size="sm"
            href={withParams(page.url, { file: String(index) }) + `#file-${index}`}
          >
            Show file
          </Button>
        </div>
      {/if}
    </details>
  </Panel>
{/each}
