<script lang="ts">
import ChevronRight from "@lucide/svelte/icons/chevron-right";
import Database from "@lucide/svelte/icons/database";
import { Chip, MediaArtwork, Notice, Pagination, Select } from "@trakkin/svelte";
import { cubicOut } from "svelte/easing";
import { prefersReducedMotion } from "svelte/motion";
import { slide } from "svelte/transition";
import { getErrorMessage } from "#/lib/api/client.ts";
import { listChangedMappings, type ChangelogSources, type Day } from "#/lib/api/generated/client.ts";
import Artwork from "#/lib/components/catalog/Artwork.svelte";
import { countMappings, type Loaded, type Request, type View } from "#/routes/changelog/changes.ts";

type Props = {
  day: Day;
  sources: ChangelogSources;
  columns: number;
  size: number;
  selected?: number;
  view?: View;
  loaded?: Loaded;
  link: (request: Request, item: number) => string;
  onview: (view?: View) => void;
  onload: (loaded: Loaded) => void;
};

const dayLength = 86_400_000;

let { day, sources, columns, size, selected, view, loaded, link, onview, onload }: Props = $props();

const id = $props.id();
const date = $derived(new Date(day.day));
const age = $derived(Math.floor(Date.now() / dayLength) - date.getTime() / dayLength);
const name = $derived(age === 0 ? "Today" : age === 1 ? "Yesterday" : format({ weekday: "long" }));
const incomplete = $derived(day.entries.filter(({ complete }) => !complete));
const entriesAdded = $derived(day.entries.reduce((total, { added }) => total + added, 0));
const entriesChanged = $derived(day.entries.reduce((total, { updated, removed }) => total + updated + removed, 0));
const totals = $derived([
  { change: "added", label: "new", sign: "+", tone: "text-success", count: countMappings(day, "added") },
  { change: "updated", label: "updated", sign: "", tone: "text-text-primary", count: countMappings(day, "updated") },
  { change: "removed", label: "removed", sign: "\u2212", tone: "text-danger", count: countMappings(day, "removed") },
  {
    change: "entries",
    label: "entries",
    sign: "",
    tone: "text-text-primary",
    count: entriesAdded || entriesChanged,
  },
] as const);

const change = $derived(view?.change === "entries" ? undefined : view?.change);
const pair = $derived(view?.sources);
const offset = $derived(view && size ? Math.floor(view.offset / size) * size : 0);
const total = $derived(change ? countMappings(day, change, pair) : 0);
const paged = $derived(!!change && countMappings(day, change) > size);
const height = $derived(Math.ceil((paged ? size : total) / columns));
const pairs = $derived(
  change
    ? day.mappings
        .filter((changes) => changes[change])
        .toSorted((a, b) => b[change] - a[change])
        .map((changes) => ({
          label: `${changes.sources.split("+").map(source).join(" and ")} \u00b7 ${changes[change].toLocaleString()}`,
          value: changes.sources,
        }))
    : [],
);
const request = $derived<Request | undefined>(
  change && size ? { change, sources: pair, offset, limit: size } : undefined,
);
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

function format(options: Intl.DateTimeFormatOptions) {
  return date.toLocaleDateString(undefined, { ...options, timeZone: "UTC" });
}

function source(namespace: string) {
  return sources[namespace]?.name ?? namespace;
}

function toggle() {
  const first = totals.find(({ count }) => count)?.change ?? "entries";
  onview(view ? undefined : { change: first, offset: 0 });
}
</script>

<section
  aria-labelledby={id}
  class="border-b border-border-subtle"
>
  <div
    class={[
      "page-gutter grid grid-cols-1 items-center gap-x-4 @max-2xl:pt-2.5 @2xl:h-11 @2xl:grid-cols-[minmax(15.5rem,1.5fr)_repeat(3,minmax(0,1fr))_minmax(7rem,1fr)]",
      view ? "sticky top-0 z-10 bg-surface-workspace shadow-[0_1px_var(--border-subtle)]" : "interactive-row relative",
    ]}
  >
    <h2 class="flex min-w-0 items-center gap-2 text-label">
      <button
        type="button"
        {id}
        aria-expanded={!!view}
        onclick={toggle}
        class="flex shrink-0 cursor-pointer items-center gap-2 outline-none after:absolute after:inset-0 focus-visible:after:shadow-[inset_2px_0_var(--accent)]"
      >
        <ChevronRight
          size={14}
          aria-hidden="true"
          class={[
            "shrink-0 text-text-muted transition-transform duration-(--motion-emphasis) ease-kinetic",
            view && "rotate-90",
          ]}
        />
        <span class="font-medium text-text-primary">{name}</span>
        <span class="whitespace-nowrap text-text-muted tabular-nums">
          {format({
            day: "numeric",
            month: "short",
            year: date.getUTCFullYear() === new Date().getUTCFullYear() ? undefined : "numeric",
          })}
        </span>
      </button>
      {#if incomplete.length}
        <Chip
          size="xs"
          tone="warning"
          status
          class="min-w-0 shrink!"
          title={incomplete.map((entries) => source(entries.source)).join(", ")}
        >
          <span class="truncate">
            {incomplete.length === 1 ? source(incomplete[0].source) : `${incomplete.length} sources`} incomplete
          </span>
        </Chip>
      {/if}
    </h2>
    <div class="flex flex-wrap gap-x-4 pl-5.5 @2xl:contents">
      {#each totals as { change, label, sign, tone, count } (change)}
        {const active = $derived(view?.change === change)}
        <div
          class={[
            "flex h-9 min-w-0 @2xl:h-11",
            change === "entries" && "@2xl:justify-end",
            !count && "@max-2xl:hidden",
          ]}
        >
          {#if count}
            <button
              type="button"
              aria-pressed={active}
              onclick={() => onview(active ? undefined : { change, offset: 0 })}
              class={[
                "group/total relative z-1 cursor-pointer text-label whitespace-nowrap outline-none focus-visible:ring-2 focus-visible:ring-accent/50 focus-visible:ring-inset",
                "after:absolute after:inset-x-0 after:bottom-0 after:h-0.5 after:rounded-t-full after:bg-accent after:transition-opacity",
                active ? "after:opacity-100" : "after:opacity-0",
              ]}
            >
              <span class={["font-medium tabular-nums", tone]}>{sign}{count.toLocaleString()}</span>
              <span
                class={[
                  "transition-colors group-hover/total:text-text-secondary",
                  active ? "text-text-secondary" : "text-text-muted",
                ]}
              >
                {label}
                {#if change === "entries"}<span class="@max-md:hidden">{entriesAdded ? "added" : "changed"}</span>{/if}
              </span>
            </button>
          {/if}
        </div>
      {/each}
    </div>
  </div>

  {#if view}
    <div transition:slide={{ duration: prefersReducedMotion.current ? 0 : 200, easing: cubicOut }}>
      {#if view.change === "entries"}
        <dl class="page-gutter grid grid-cols-2 gap-x-6 gap-y-4 py-4 @2xl:grid-cols-5">
          {#each day.entries as entries (entries.source)}
            {const icon = $derived(sources[entries.source]?.icon_url)}
            <div class="min-w-0">
              <dt class="flex min-w-0 items-center gap-2 text-label font-medium text-text-secondary">
                <MediaArtwork
                  shape="square"
                  frame="thumbnail"
                  images={icon ? [{ src: icon, fit: "contain" }] : []}
                  class="size-5 shrink-0 [&_img]:p-[10%]"
                >
                  {#snippet placeholder()}
                    <Database
                      size={11}
                      aria-hidden="true"
                    />
                  {/snippet}
                </MediaArtwork>
                <span class="truncate">{source(entries.source)}</span>
              </dt>
              <dd class="mt-1 flex flex-wrap gap-x-2.5 text-label tabular-nums">
                {#if entries.added}
                  <span
                    title="Added"
                    class="text-success"
                  >
                    +{entries.added.toLocaleString()}
                  </span>
                {/if}
                {#if entries.updated}
                  <span
                    title="Updated"
                    class="text-text-muted"
                  >
                    ~{entries.updated.toLocaleString()}
                  </span>
                {/if}
                {#if entries.removed}
                  <span
                    title="Removed"
                    class="text-danger"
                  >
                    &minus;{entries.removed.toLocaleString()}
                  </span>
                {/if}
                {#if !entries.complete}<span class="text-warning">Incomplete</span>{/if}
              </dd>
            </div>
          {/each}
        </dl>
      {:else}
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
              {#each rows as { key, entry, detail, item, href } (key)}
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
                      title={entry.title || entry.reference}
                      class={[
                        "block scroll-mt-16 scroll-mb-8 truncate text-label font-medium outline-none after:absolute after:inset-0 after:rounded-control focus-visible:after:ring-2 focus-visible:after:ring-accent",
                        removed ? "text-text-muted" : "text-text-primary",
                      ]}
                    >
                      {entry.title || entry.reference}
                    </a>
                    <p class="truncate text-meta text-text-muted">{detail}</p>
                  </div>
                </li>
              {/each}
            </ul>
          {/if}
          {#if paged}
            <div class="mt-1.5 flex items-center gap-x-3 text-meta text-text-muted">
              <span class="whitespace-nowrap tabular-nums">
                {(offset + 1).toLocaleString()}&ndash;{Math.min(offset + size, total).toLocaleString()} of {total.toLocaleString()}
              </span>
              {#if pairs.length > 1}
                <Select
                  ariaLabel="Sources"
                  controlSize="sm"
                  class="max-w-56 min-w-0 flex-1"
                  value={pair ?? "*"}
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
      {/if}
    </div>
  {/if}
</section>
