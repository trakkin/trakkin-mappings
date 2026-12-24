<script lang="ts">
import { resolve } from "$app/paths";
import ArrowUpRight from "@lucide/svelte/icons/arrow-up-right";
import { MappingOperator } from "@trakkin/mapping-editor";
import { Chip, Panel } from "@trakkin/svelte";
import Artwork from "#/lib/components/catalog/Artwork.svelte";
import { sourceOf } from "#/lib/components/catalog/outline.ts";
import SourceTile from "#/lib/components/catalog/SourceTile.svelte";
import { sideDetail, type Side } from "#/lib/components/mappings/pair.ts";
import { sourceName } from "#/lib/state/sources.ts";

type Props = { left: Side[]; right: Side[]; operator: string; label?: string; relation?: string };

let { left, right, operator, label, relation }: Props = $props();
</script>

<Panel class="@container overflow-hidden">
  {#if label}
    <div class="flex flex-wrap items-center gap-2 border-b border-border-subtle bg-white/2 px-3 py-2 text-label">
      {#if relation}<strong class="font-semibold">{relation}</strong>{/if}
      <span class="ml-auto text-meta text-text-muted">{label}</span>
    </div>
  {/if}
  <div class="grid items-center gap-3 p-3 @md:grid-cols-[minmax(0,1fr)_auto_minmax(0,1fr)]">
    {#each [left, right] as sides, i}
      {#if i}
        <span class="@md:text-center"><MappingOperator value={operator} /></span>
      {/if}
      <div class="min-w-0 space-y-3">
        {#each sides as side (side.entry.reference)}
          {const { entry, additional } = $derived(side)}
          {const source = $derived(sourceOf(entry.reference))}
          <div class="flex min-w-0 items-center gap-3">
            <Artwork
              {entry}
              width="w-12"
            />
            <div class="min-w-0 space-y-0.5">
              <p class="flex items-center gap-1.5 text-meta text-text-muted">
                <SourceTile
                  {source}
                  size="sm"
                  labelled
                />
                {#if entry.source_url}
                  <a
                    href={entry.source_url}
                    target="_blank"
                    rel="noopener noreferrer"
                    class="hover:text-accent"
                  >
                    {sourceName(source)}<ArrowUpRight
                      size={12}
                      class="ml-0.5 inline"
                      aria-hidden="true"
                    />
                  </a>
                {:else}
                  {sourceName(source)}
                {/if}
              </p>
              <p class="line-clamp-2 text-label font-medium wrap-anywhere">
                <a
                  href={resolve("") + "?" + new URLSearchParams({ selected: entry.reference })}
                  title={entry.title || entry.reference}
                  class="hover:text-accent"
                >
                  {entry.title || entry.reference}
                </a>
                {#if additional}<Chip size="xs">+{additional}</Chip>{/if}
              </p>
              <p class="text-meta wrap-anywhere text-accent">{sideDetail(side)}</p>
            </div>
          </div>
        {/each}
      </div>
    {/each}
  </div>
</Panel>
