<script lang="ts">
import { resolve } from "$app/paths";
import Database from "@lucide/svelte/icons/database";
import GitCompareArrows from "@lucide/svelte/icons/git-compare-arrows";
import Layers from "@lucide/svelte/icons/layers";
import { Chip, EmptyState, PageFrame, SectionHeading } from "@trakkin/svelte";
import Coverage from "#/routes/sources/Coverage.svelte";
import SourceCard from "#/routes/sources/SourceCard.svelte";
import type { PageProps as Props } from "./$types";

let { data }: Props = $props();

const { mappings } = $derived(data.catalogs);
const sources = $derived(data.catalogs.sources.toSorted((a, b) => b.entries - a.entries));
const entries = $derived(sources.reduce((total, source) => total + source.entries, 0));
</script>

<PageFrame title="Sources">
  <div class="page-gutter @container max-w-7xl space-y-(--section-gap) py-(--section-gap)">
    {#if sources.length}
      <section class="space-y-4">
        <div class="flex flex-wrap items-center gap-x-5 gap-y-2 text-label text-text-secondary tabular-nums">
          <SectionHeading
            icon={Layers}
            class="grow @max-md:hidden"
          >
            Catalogs <Chip size="xs">{sources.length}</Chip>
          </SectionHeading>
          <a
            href={resolve("")}
            class="inline-flex items-center gap-1.5 hover:text-accent"
          >
            <Database
              size={14}
              class="text-text-muted"
              aria-hidden="true"
            />
            {entries.toLocaleString()}
            {entries === 1 ? "entry" : "entries"}
          </a>
          {#if mappings !== null}
            <span class="inline-flex items-center gap-1.5">
              <GitCompareArrows
                size={14}
                class="text-text-muted"
                aria-hidden="true"
              />
              {mappings.toLocaleString()}
              {mappings === 1 ? "mapping" : "mappings"}
            </span>
          {/if}
        </div>
        <div class="grid grid-cols-[repeat(auto-fill,minmax(min(100%,20rem),1fr))] gap-4">
          {#each sources as source (source.namespace)}
            <SourceCard
              {source}
              indexed={mappings !== null}
            />
          {/each}
        </div>
        <p class="text-meta text-text-muted">
          {#if mappings === null}
            This server hasn't indexed the mapping repository yet.
          {:else}
            A mapping can link multiple sources. It counts once in the total.
          {/if}
        </p>
      </section>
      {#if mappings !== null}<Coverage {sources} />{/if}
    {:else}
      <EmptyState
        title="No catalogs"
        icon={Database}
        description="Index a catalog to make it searchable."
      />
    {/if}
  </div>
</PageFrame>
