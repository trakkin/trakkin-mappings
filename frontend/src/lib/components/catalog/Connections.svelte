<script lang="ts">
import { page } from "$app/state";
import ArrowRight from "@lucide/svelte/icons/arrow-right";
import ChevronUp from "@lucide/svelte/icons/chevron-up";
import GitCompareArrows from "@lucide/svelte/icons/git-compare-arrows";
import { Chip, SectionHeading } from "@trakkin/svelte";
import type { Entry } from "#/lib/api/generated/client.ts";
import Artwork from "#/lib/components/catalog/Artwork.svelte";
import { entryName, sourceOf, type Group } from "#/lib/components/catalog/outline.ts";
import SourceTile from "#/lib/components/catalog/SourceTile.svelte";
import { withParams } from "#/lib/state/location.ts";
import { withItem } from "#/lib/state/selection.ts";
import { sourceName } from "#/lib/state/sources.ts";

type Props = { groups: Group[]; entries: Record<string, Entry> };

const limit = 5;

let { groups, entries }: Props = $props();

let expanded = $state<string[]>([]);
</script>

{#each groups as { source, lines, covered } (source)}
  {const long = $derived(lines.length > limit + 1)}
  {const open = $derived(expanded.includes(source))}
  <section class="space-y-1.5">
    <SectionHeading level={3}>
      <SourceTile
        {source}
        size="sm"
        labelled
      />{sourceName(source)}
      {#if lines.length > 1}<Chip size="xs">{lines.length}</Chip>{/if}
      {#if covered && covered[0] < covered[1]}
        <Chip
          size="xs"
          tone="warning"
        >
          {covered[0]} of {covered[1]} mapped
        </Chip>
      {/if}
    </SectionHeading>
    <ul class="-mx-2">
      {#each long && !open ? lines.slice(0, limit) : lines as { to, via, here, there, title } (to)}
        {const name = $derived(entryName(entries[to]))}
        <li>
          <a
            href={withParams(page.url, { mapping: to })}
            data-sveltekit-reset="false"
            class="flex h-13 items-center gap-3 rounded-control px-2 hover:bg-white/4"
          >
            <Artwork entry={entries[to]} />
            <span class="min-w-0 flex-1">
              <span
                class="block truncate text-label font-medium"
                title={name}
              >
                {name}
              </span>
              <span class="flex min-w-0 items-center gap-1.5 text-meta text-text-muted tabular-nums">
                {#if here && here !== there}
                  <span
                    class="max-w-3/5 truncate"
                    title={here}
                  >
                    {here}
                  </span>
                  <ArrowRight
                    size={12}
                    class="shrink-0"
                    aria-label="to"
                  />
                {/if}
                <span
                  class="truncate text-text-secondary"
                  title={there}
                >
                  {there}{#if title}&nbsp;&middot; {title}{/if}
                </span>
              </span>
            </span>
            {#if via}<span class="shrink-0 text-meta text-text-muted">via {sourceName(sourceOf(via))}</span>{/if}
          </a>
        </li>
      {/each}
      {#if long}
        <li>
          <button
            type="button"
            aria-expanded={open}
            class="flex h-13 w-full cursor-pointer items-center gap-3 rounded-control px-2 text-left text-label text-text-secondary hover:bg-white/4 hover:text-text-primary"
            onclick={() => (expanded = withItem(expanded, source, !open))}
          >
            <span class="relative grid shrink-0 place-items-center">
              <Artwork
                entry={entries[lines[limit].to]}
                class={open ? "opacity-0" : "opacity-35"}
              />
              <span
                aria-hidden="true"
                class="absolute text-meta font-semibold text-white tabular-nums"
              >
                {#if open}<ChevronUp size={16} />{:else}+{lines.length - limit}{/if}
              </span>
            </span>
            {open ? "Show fewer" : `Show all ${lines.length}`}
          </button>
        </li>
      {/if}
    </ul>
  </section>
{:else}
  <section class="space-y-2">
    <SectionHeading
      level={3}
      icon={GitCompareArrows}
    >
      Mappings
    </SectionHeading>
    <p class="text-label text-text-muted">Not mapped to anything yet.</p>
  </section>
{/each}
