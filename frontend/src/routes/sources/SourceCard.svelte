<script lang="ts">
import { resolve } from "$app/paths";
import ArrowRight from "@lucide/svelte/icons/arrow-right";
import Database from "@lucide/svelte/icons/database";
import ExternalLink from "@lucide/svelte/icons/external-link";
import { MediaArtwork, Panel } from "@trakkin/svelte";
import type { SourceSummary } from "#/lib/api/generated/client.ts";
import { filterBy } from "#/lib/components/search/filters.ts";

type Props = { source: SourceSummary; indexed: boolean };

let { source, indexed }: Props = $props();

const name = $derived(source.attribution?.name ?? source.namespace);
const entries = $derived({ source: source.namespace });
const mapped = $derived({
  ...entries,
  filter: filterBy("mapped", "nn"),
});
</script>

{#snippet metric(label: string, count: number, query: Record<string, string>)}
  <a
    href={resolve("") + "?" + new URLSearchParams(query)}
    aria-label={`Browse ${name}, ${count.toLocaleString()} ${label.toLowerCase()}`}
    class="group min-w-0 space-y-1 px-3 hover:text-accent @xs:px-5"
  >
    <span class="block text-xl leading-tight font-semibold tracking-tight tabular-nums @xs:text-[1.375rem]">
      {count.toLocaleString()}
    </span>
    <span class="flex items-center gap-1.5 text-label text-text-muted group-hover:text-inherit">
      {label}
      <ArrowRight
        size={13}
        aria-hidden="true"
      />
    </span>
  </a>
{/snippet}

<Panel
  element="section"
  aria-label={name}
  class="@container flex min-w-0 flex-col overflow-hidden"
>
  <header class="flex items-center gap-2 px-3 py-4 @xs:gap-3 @xs:p-5">
    <MediaArtwork
      shape="square"
      images={source.icon_url ? [{ src: source.icon_url, fit: "contain" }] : []}
      class="size-10 shrink-0 @xs:size-11 [&_img]:p-[10%]"
    >
      {#snippet placeholder()}
        <Database
          size={20}
          class="text-accent"
          aria-hidden="true"
        />
      {/snippet}
    </MediaArtwork>
    <div class="min-w-0 grow space-y-0.5">
      <h2 class="text-heading font-semibold wrap-anywhere">
        {#if source.attribution}
          <a
            href={source.attribution.url}
            target="_blank"
            rel="noopener noreferrer"
            class="inline-flex items-center gap-1.5 hover:text-accent"
          >
            {name}
            <ExternalLink
              size={13}
              class="shrink-0 text-text-muted"
              aria-hidden="true"
            />
          </a>
        {:else}
          {name}
        {/if}
      </h2>
      {#if source.attribution}
        <p class="font-mono text-meta wrap-anywhere text-text-muted">{source.namespace}</p>
      {/if}
    </div>
  </header>
  <div class={["grid divide-x divide-border-subtle pb-4 @xs:pb-5", indexed && "grid-cols-2"]}>
    {@render metric("Entries", source.entries, entries)}
    {#if indexed}
      {@render metric("Mappings", source.mappings, mapped)}
    {/if}
  </div>
  {#if source.attribution}
    <footer class="grow border-t border-border-subtle bg-white/2 p-3 text-label text-text-secondary @xs:px-5">
      {source.attribution.note}
    </footer>
  {/if}
</Panel>
