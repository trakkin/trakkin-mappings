<script lang="ts">
import { resolve } from "$app/paths";
import Database from "@lucide/svelte/icons/database";
import GitCompareArrows from "@lucide/svelte/icons/git-compare-arrows";
import Layers from "@lucide/svelte/icons/layers";
import { Chip, EmptyState, PageFrame, SectionHeading } from "@trakkin/svelte";
import SourceCard from "#/routes/sources/SourceCard.svelte";
import type { PageProps as Props } from "./$types";

let { data }: Props = $props();

const sources = $derived(data.sources.toSorted((a, b) => b.items - a.items));
const items = $derived(sources.reduce((total, source) => total + source.items, 0));
const published = $derived(sources.some((source) => source.published));
</script>

<PageFrame title="Sources">
  <div class="page-gutter @container max-w-7xl space-y-4 py-(--section-gap)">
    {#if sources.length}
      <div class="flex flex-wrap items-center gap-x-5 gap-y-2 text-label text-text-secondary tabular-nums">
        <SectionHeading
          icon={Layers}
          class="grow @max-md:hidden"
        >
          Catalogs <Chip size="xs">{sources.length}</Chip>
        </SectionHeading>
        <a
          href={published ? resolve("?context=catalog") : undefined}
          aria-label={published ? `Browse all catalog items, ${items.toLocaleString()} total` : undefined}
          class={["inline-flex items-center gap-1.5", published && "hover:text-accent"]}
        >
          <Database
            size={14}
            class="text-text-muted"
            aria-hidden="true"
          />
          {items.toLocaleString()}
          {items === 1 ? "item" : "items"}
        </a>
        {#if data.mappings !== null}
          <a
            href={resolve("/")}
            aria-label={`Browse all mappings, ${data.mappings.toLocaleString()} reviewed`}
            class="inline-flex items-center gap-1.5 hover:text-accent"
          >
            <GitCompareArrows
              size={14}
              class="text-text-muted"
              aria-hidden="true"
            />
            {data.mappings.toLocaleString()}
            {data.mappings === 1 ? "mapping" : "mappings"}
          </a>
        {/if}
      </div>
      <div class="grid grid-cols-[repeat(auto-fill,minmax(min(100%,20rem),1fr))] gap-4">
        {#each sources as source (source.namespace)}
          <SourceCard
            {source}
            indexed={data.mappings !== null}
          />
        {/each}
      </div>
      <p class="text-meta text-text-muted">
        {#if data.mappings === null}
          This server hasn't indexed the mapping repository yet.
        {:else}
          A mapping can link multiple sources. It counts once in the total.
        {/if}
      </p>
    {:else}
      <EmptyState
        title="No catalogs"
        icon={Database}
        description="Index a catalog to make it searchable."
      />
    {/if}
  </div>
</PageFrame>
