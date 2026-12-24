<script lang="ts">
import ChevronRight from "@lucide/svelte/icons/chevron-right";
import { Chip } from "@trakkin/svelte";
import { cubicOut } from "svelte/easing";
import { prefersReducedMotion } from "svelte/motion";
import { slide } from "svelte/transition";
import type { Day } from "#/lib/api/generated/client.ts";
import { sourceName } from "#/lib/state/sources.ts";
import { countMappings, type Loaded, type Request, type View } from "#/routes/changelog/changes.ts";
import DayEntries from "#/routes/changelog/DayEntries.svelte";
import DayMappings from "#/routes/changelog/DayMappings.svelte";

type Props = {
  day: Day;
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

let { day, columns, size, selected, view, loaded, link, onview, onload }: Props = $props();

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

function format(options: Intl.DateTimeFormatOptions) {
  return date.toLocaleDateString(undefined, { ...options, timeZone: "UTC" });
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
          title={incomplete.map(({ source }) => sourceName(source)).join(", ")}
        >
          <span class="truncate">
            {incomplete.length === 1 ? sourceName(incomplete[0].source) : `${incomplete.length} sources`} incomplete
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
        <DayEntries changes={day.entries} />
      {:else}
        <DayMappings
          {day}
          {name}
          change={view.change}
          {view}
          {columns}
          {size}
          {selected}
          {loaded}
          {link}
          {onview}
          {onload}
        />
      {/if}
    </div>
  {/if}
</section>
