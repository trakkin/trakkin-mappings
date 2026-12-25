<script lang="ts">
import Plus from "@lucide/svelte/icons/plus";
import Search from "@lucide/svelte/icons/search";
import { Button, Notice, SectionHeading, Spinner, TextInput } from "@trakkin/svelte";
import { untrack } from "svelte";
import { getErrorMessage } from "#/lib/api/client.ts";
import { listEntries, type CatalogEntry, type Entry } from "#/lib/api/generated/client.ts";
import Artwork from "#/lib/components/catalog/Artwork.svelte";
import { entryName, sourceOf } from "#/lib/components/catalog/outline.ts";
import SourceTile from "#/lib/components/catalog/SourceTile.svelte";
import { sideDetail } from "#/lib/components/mappings/pair.ts";
import { filterBy } from "#/lib/components/search/filters.ts";
import { composeLink } from "#/lib/state/compose.ts";
import { sourceName } from "#/lib/state/sources.ts";

type Props = { entry: Entry; target: string | null };

let { entry, target }: Props = $props();

const own = $derived(sourceOf(entry.reference));
let term = $derived(entry.title);
let found = $state<CatalogEntry[]>();
let failure = $state("");

$effect(() => {
  const query = {
    q: term.trim(),
    limit: 6,
    ...(target ? { source: target } : { filter: filterBy("source", "ne", own) }),
  };
  failure = "";
  if (!query.q) {
    found = [];
    return;
  }
  const controller = new AbortController();
  const timer = setTimeout(
    () => {
      listEntries(query, { signal: controller.signal }).then(
        ({ entries, error }) => {
          found = entries;
          failure = error ?? "";
        },
        (cause) => {
          if (!controller.signal.aborted) failure = getErrorMessage(cause);
        },
      );
    },
    untrack(() => found) ? 250 : 0,
  );
  return () => {
    clearTimeout(timer);
    controller.abort();
  };
});
</script>

<section class="space-y-2">
  {#if target}
    <SectionHeading level={3}>
      <SourceTile
        source={target}
        size="sm"
        labelled
      />Find it at {sourceName(target)}
    </SectionHeading>
  {:else}
    <SectionHeading
      level={3}
      icon={Search}
    >
      Find it at another source
    </SectionHeading>
  {/if}
  <TextInput
    type="search"
    aria-label={target ? `Search ${sourceName(target)}` : "Search other sources"}
    bind:value={term}
  />
  {#if failure}
    <Notice>{failure}</Notice>
  {:else if !found}
    <div class="grid h-13 place-items-center text-text-muted"><Spinner size={18} /></div>
  {:else}
    <ul class="-mx-2">
      {#each found as other (other.reference)}
        {const name = $derived(entryName(other))}
        <li class="flex h-13 items-center gap-3 rounded-control px-2 hover:bg-white/4">
          <Artwork entry={other} />
          <span class="min-w-0 flex-1">
            <span
              class="block truncate text-label font-medium"
              title={name}
            >
              {name}
            </span>
            <span class="flex items-center gap-1.5 text-meta text-text-muted">
              <SourceTile
                source={sourceOf(other.reference)}
                size="sm"
              />
              {sideDetail({ entry: other })}
            </span>
          </span>
          <Button
            {...composeLink({ left: entry.reference, right: other.reference })}
            size="sm"
            icon={Plus}
            aria-label={`Map to ${name}`}
          >
            Map
          </Button>
        </li>
      {:else}
        <li class="px-2 py-2 text-label text-text-muted">No results</li>
      {/each}
    </ul>
  {/if}
</section>
