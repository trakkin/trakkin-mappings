<script lang="ts">
import { relationLabel } from "@trakkin/mapping-editor";
import { Notice, Pagination, Select } from "@trakkin/svelte";
import { getErrorMessage } from "#/lib/api/client.ts";
import { listChangedMappings, type Day } from "#/lib/api/generated/client.ts";
import Artwork from "#/lib/components/catalog/Artwork.svelte";
import { entryName, written } from "#/lib/components/catalog/outline.ts";
import { sideDetail } from "#/lib/components/mappings/pair.ts";
import { resultRange } from "#/lib/state/pagination.ts";
import { sourceName } from "#/lib/state/sources.ts";
import { countMappings, type Loaded, type MappingsView, type Request } from "#/routes/changelog/changes.ts";

type Props = {
  day: Day;
  /** The day as its heading shows it. */
  name: string;
  view: MappingsView;
  columns: number;
  size: number;
  selected?: number;
  loaded?: Loaded;
  link: (request: Request, item: number) => string;
  onview: (view: MappingsView) => void;
  onload: (loaded: Loaded) => void;
};

let { day, name, view, columns, size, selected, loaded, link, onview, onload }: Props = $props();

const { change, sources } = $derived(view);
const offset = $derived(size ? Math.floor(view.offset / size) * size : 0);
const total = $derived(countMappings(day, change, sources));
const paged = $derived(countMappings(day, change) > size);
const height = $derived(Math.ceil((paged ? size : total) / columns));
const pairs = $derived(
  day.mappings
    .filter((changes) => changes[change])
    .toSorted((a, b) => b[change] - a[change])
    .map((changes) => ({
      label: `${changes.sources.split("+").map(sourceName).join(" and ")} \u00b7 ${changes[change].toLocaleString()}`,
      value: changes.sources,
    })),
);
const request = $derived<Request | undefined>(size ? { change, sources, offset, limit: size } : undefined);
const loading = $derived(loaded?.request !== request);
const results = $derived(loaded?.request.change === change ? loaded : undefined);
const rows = $derived(
  results?.mappings.map((mapping, i) => {
    const item = results.request.offset + i;
    return { ...mapping, item, href: link(results.request, item) };
  }),
);

$effect(() => {
  if (!request) return;
  const current = request;
  const controller = new AbortController();
  listChangedMappings(day.day, current, { signal: controller.signal }).then(
    (mappings) => onload({ request: current, mappings }),
    (error) => {
      if (!controller.signal.aborted) onload({ request: current, mappings: [], failure: getErrorMessage(error) });
    },
  );
  return () => controller.abort();
});
</script>

<div class="page-gutter @container py-2.5">
  {#if results?.failure}
    <Notice>{results.failure}</Notice>
  {:else}
    <ul
      aria-busy={loading}
      class="-mx-1.5 grid content-start gap-x-1"
      style:grid-template-columns={`repeat(${columns},minmax(0,1fr))`}
      style:min-height={`${height * 3.25}rem`}
    >
      {#each rows as { key, entry, pair, places, item, href } (key)}
        {const removed = $derived(change === "removed")}
        <li
          class={[
            "relative flex h-13 min-w-0 items-center gap-2.5 rounded-control px-1.5 transition-colors duration-(--motion-fast)",
            item === selected ? "bg-accent/8" : "hover:bg-white/4",
          ]}
        >
          <Artwork
            {entry}
            class={removed ? "opacity-50 grayscale" : undefined}
          />
          <div class="min-w-0">
            <a
              {href}
              data-sveltekit-reset="false"
              aria-current={item === selected ? "true" : undefined}
              title={entryName(entry)}
              class={[
                "block scroll-mt-16 scroll-mb-8 truncate text-label font-medium outline-none after:absolute after:inset-0 after:rounded-control focus-visible:after:ring-2 focus-visible:after:ring-accent",
                removed ? "text-text-muted" : "text-text-primary",
              ]}
            >
              {entryName(entry)}
            </a>
            <p class="truncate text-meta text-text-muted">
              {places.length
                ? written(places)
                : pair.operator === "<=>"
                  ? sideDetail({ entry })
                  : relationLabel(pair.operator)}
            </p>
          </div>
        </li>
      {/each}
    </ul>
  {/if}
  {#if paged}
    <div class="mt-1.5 flex items-center gap-x-3 text-meta text-text-muted">
      <span class="whitespace-nowrap tabular-nums">
        {resultRange({ offset, next: offset + size < total }, Math.min(size, total - offset), total)}
      </span>
      {#if pairs.length > 1}
        <Select
          ariaLabel="Sources"
          controlSize="sm"
          class="max-w-56 min-w-0 flex-1"
          value={sources ?? "*"}
          items={[{ label: "All sources", value: "*" }, ...pairs]}
          onValueChange={(value) => onview({ ...view, sources: value === "*" ? undefined : value, offset: 0 })}
        />
      {/if}
      <Pagination
        label={`${name} changes`}
        class="ml-auto"
        pageIndex={offset / size}
        {loading}
        hasNext={offset + size < total}
        onprevious={() => onview({ ...view, offset: offset - size })}
        onnext={() => onview({ ...view, offset: offset + size })}
      />
    </div>
  {/if}
</div>
