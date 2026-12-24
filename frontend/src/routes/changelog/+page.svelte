<script lang="ts">
import { goto } from "$app/navigation";
import { resolve } from "$app/paths";
import { navigating, page } from "$app/state";
import ArrowLeft from "@lucide/svelte/icons/arrow-left";
import ArrowRight from "@lucide/svelte/icons/arrow-right";
import History from "@lucide/svelte/icons/history";
import { EmptyState, IconButton, Notice, PageFrame, Spinner, TextInput } from "@trakkin/svelte";
import { SvelteMap } from "svelte/reactivity";
import { Change } from "#/lib/api/generated/client.ts";
import Inspector from "#/lib/components/catalog/Inspector.svelte";
import ChangeDetails from "#/routes/changelog/ChangeDetails.svelte";
import { countMappings, type Loaded, type View } from "#/routes/changelog/changes.ts";
import DaySection from "#/routes/changelog/DaySection.svelte";
import type { PageProps as Props } from "./$types";

let { data }: Props = $props();

const dates = new Intl.DateTimeFormat(undefined, {
  day: "numeric",
  month: "short",
  year: "numeric",
  timeZone: "UTC",
});
const views = new SvelteMap<string, View>();
const loaded = new SvelteMap<string, Loaded>();
let width = $state(0);

const columns = $derived(width < 480 ? 2 : Math.max(3, Math.floor(width / 190)));
const rows = $derived(width < 480 ? 7 : 5);
const date = $derived(page.url.searchParams.get("date"));
const back = $derived(dateLink(date));

const selection = $derived.by(() => {
  const { searchParams } = page.url;
  const day = data.days.find(({ day }) => day === searchParams.get("day"));
  const change = Object.values(Change).find((value) => value === searchParams.get("change"));
  if (!day || !change) return;
  const sources = searchParams.get("sources") ?? undefined;
  const item = Number(searchParams.get("item") ?? NaN);
  const total = countMappings(day, change, sources);
  if (!Number.isInteger(item) || item < 0 || item >= total) return;
  return { day: day.day, change, sources, item, total };
});

const results = $derived.by(() => {
  const result = selection && loaded.get(selection.day);
  if (result?.request.change === selection?.change && result?.request.sources === selection?.sources) return result;
});
const index = $derived(selection && results ? selection.item - results.request.offset : -1);
const mapping = $derived(results?.mappings[index]);

$effect.pre(() => {
  if (!selection) return;
  const { day, change, sources, item } = selection;
  views.set(day, { change, sources, offset: item });
});

function dateLink(date: string | null) {
  return resolve("changelog") + (date && date !== data.last ? `?${new URLSearchParams({ date })}` : "");
}

function changeLink(day: string, { change, sources }: Pick<View, "change" | "sources">, item: number) {
  const query = { ...(date && { date }), day, change, ...(sources && { sources }), item: String(item) };
  return resolve("changelog") + "?" + new URLSearchParams(query);
}

function show(day: string, view?: View) {
  if (view) views.set(day, view);
  else views.delete(day);
  if (selection?.day === day) void goto(back, { reset: false });
}
</script>

<PageFrame title="Changelog">
  <div
    data-page-scroll
    class="min-h-0 flex-1 overflow-auto overscroll-contain"
  >
    <div
      class="@container"
      bind:clientWidth={width}
    >
      {#each data.days as day (day.day)}
        <DaySection
          {day}
          sources={data.sources}
          {columns}
          size={width && columns * rows}
          selected={selection?.day === day.day ? selection.item : undefined}
          view={views.get(day.day)}
          loaded={loaded.get(day.day)}
          link={(request, item) => changeLink(day.day, request, item)}
          onview={(view) => show(day.day, view)}
          onload={(result) => loaded.set(day.day, result)}
        />
      {:else}
        <EmptyState
          title="No changes yet"
          icon={History}
          description="New days appear here when mappings change or a source is synced."
        />
      {/each}
    </div>
  </div>
  {#if data.first && data.last}
    <footer
      class="page-gutter flex shrink-0 flex-wrap items-center justify-between gap-x-3 gap-y-2 border-t border-border-subtle py-2 text-meta text-text-muted"
    >
      <span
        aria-live="polite"
        class="tabular-nums"
      >
        {dates.formatRange(new Date(data.days.at(-1)!.day), new Date(data.days[0].day))}
      </span>
      <nav
        aria-label="Changelog dates"
        aria-busy={!!navigating.to}
        class="ml-auto flex shrink-0 items-center gap-1"
      >
        <IconButton
          label="Later days"
          size="sm"
          icon={ArrowLeft}
          disabled={!data.later}
          onclick={() => goto(dateLink(data.later))}
        />
        <TextInput
          type="date"
          aria-label="Jump to date"
          title="Jump to date"
          controlSize="sm"
          class="w-auto tabular-nums"
          required
          min={data.first}
          max={data.last}
          value={date ?? data.last}
          onchange={({ currentTarget }) =>
            currentTarget.validity.valid && goto(dateLink(currentTarget.value), { reset: false })}
        />
        <IconButton
          label="Earlier days"
          size="sm"
          icon={ArrowRight}
          disabled={!data.earlier}
          onclick={() => goto(dateLink(data.earlier))}
        />
      </nav>
    </footer>
  {/if}
</PageFrame>

{#if selection}
  {const { day, item, total } = $derived(selection)}
  <Inspector
    title="Mapping"
    {back}
    rows={results?.mappings.map((_, i) => ({ href: changeLink(day, selection, results.request.offset + i) })) ?? []}
    index={mapping ? index : -1}
    previous={item > 0 ? changeLink(day, selection, item - 1) : null}
    next={item + 1 < total ? changeLink(day, selection, item + 1) : null}
  >
    {#if mapping}
      <ChangeDetails
        {mapping}
        change={selection.change}
      />
    {:else if results?.failure}
      <Notice>{results.failure}</Notice>
    {:else}
      <div class="grid place-items-center py-8 text-text-muted"><Spinner size={20} /></div>
    {/if}
  </Inspector>
{/if}
