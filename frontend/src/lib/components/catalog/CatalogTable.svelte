<script
  module
  lang="ts"
>
import type { Entry } from "#/lib/api/generated/client.ts";
import type { Covered } from "#/lib/components/catalog/outline.ts";

type Match = {
  entries: Entry[];
  there: string;
  title: string | null;
  covered: Covered;
  /** Whether the rows around this one lead to the same entry. */
  continues: [above: boolean, below: boolean];
};

type Column = "source" | "kind" | "contains" | "date";

export type CatalogRow = {
  key: string;
  href: string;
  open?: string;
  entry?: Entry;
  number?: string;
  name: string;
  source?: string;
  kind?: string;
  contains?: number;
  date?: string;
  mapped: { source: string; covered?: Covered }[];
  match?: Match;
};
</script>

<script lang="ts">
import FileIcon from "@lucide/svelte/icons/file";
import FolderOpen from "@lucide/svelte/icons/folder-open";
import { Checkbox, IconButton } from "@trakkin/svelte";
import type { Snippet } from "svelte";
import Artwork from "#/lib/components/catalog/Artwork.svelte";
import SourceTile from "#/lib/components/catalog/SourceTile.svelte";
import ListHeader from "#/lib/components/layout/ListHeader.svelte";
import ListRow from "#/lib/components/layout/ListRow.svelte";
import { sourceName } from "#/lib/state/sources.ts";

type Props = {
  label: string;
  rows: CatalogRow[];
  selected: string;
  columns: Partial<Record<Column, string>>;
  comparing?: boolean;
  mapped?: Snippet;
  checked?: string[];
};

const layout = "grid grid-cols-(--compact) pr-2 pl-(--page-gutter) @xl:grid-cols-(--narrow) @3xl:grid-cols-(--wide)";

let { label, rows, selected, columns, comparing = false, mapped, checked = $bindable() }: Props = $props();

const artwork = $derived(rows.some(({ entry }) => entry));
const several = $derived(rows.some(({ match }) => match && match.entries.length > 1));
// One width for every position, so the names after them line up.
const longest = $derived(
  Math.max(0, ...rows.map(({ match }) => (match?.entries.length === 1 ? match.there.length : 0))),
);
const positions = $derived(longest > 8 ? "min-w-22" : longest > 3 ? "min-w-9" : "min-w-5 text-right");

function template(wide: boolean) {
  const widths: Record<Column, string> = {
    source: wide ? "minmax(0,1fr)" : "2.75rem",
    kind: wide ? "minmax(0,.6fr)" : "4rem",
    contains: wide ? "5rem" : "4rem",
    date: artwork ? (wide ? "minmax(0,.5fr)" : "2.75rem") : wide ? "7rem" : "6rem",
  };
  const comparison = wide ? "minmax(0,1.15fr)" : "minmax(0,1.7fr)";
  const tiles = artwork ? (wide ? "minmax(0,1.1fr)" : "8.5rem") : "11rem";
  return [
    wide && artwork ? "minmax(0,2.2fr)" : "minmax(0,1fr)",
    ...Object.entries(widths).flatMap(([name, width]) => (name in columns ? width : [])),
    comparing ? comparison : tiles,
    "2.25rem",
  ].join(" ");
}

function check(key: string, value: boolean) {
  checked = value ? [...(checked ?? []), key] : checked?.filter((other) => other !== key);
}
</script>

<div
  role="table"
  aria-label={label}
  class="@container text-label"
  style:--compact={`minmax(0,1fr) ${comparing ? "minmax(0,1.2fr)" : "8.5rem"} 2.25rem`}
  style:--narrow={template(false)}
  style:--wide={template(true)}
>
  <ListHeader class={layout}>
    <span role="columnheader">Name</span>
    {#each ["source", "kind", "contains", "date"] as const as column}
      {#if columns[column]}
        <span
          role="columnheader"
          class="@max-xl:hidden"
        >
          {columns[column]}
        </span>
      {/if}
    {/each}
    <span role="columnheader">
      {#if mapped}{@render mapped()}{:else}Mapped to{/if}
    </span>
    <span role="columnheader"><span class="sr-only">Open</span></span>
  </ListHeader>
  {#each rows as { key, href, open, entry, number, name, source, kind, contains, date, mapped, match } (key)}
    <ListRow
      {href}
      label={name}
      selected={key === selected}
      class={[layout, entry ? "h-14" : "h-11"]}
    >
      <span
        role="cell"
        class="flex min-w-0 items-center gap-3"
      >
        {#if entry}
          <Artwork {entry} />
        {:else}
          {const chosen = $derived(checked?.includes(key))}
          <span
            class={[
              "relative inline-flex h-7 min-w-9 shrink-0 items-center justify-center rounded-control px-1.5 text-meta tabular-nums",
              open ? "bg-white/6 font-medium text-text-secondary" : "text-text-muted",
            ]}
          >
            <span
              class={checked && [
                "transition-opacity",
                chosen ? "opacity-0" : "group-focus-within/row:opacity-0 pointer-fine:group-hover/row:opacity-0",
              ]}
            >
              {#if number}{number}{:else}<FileIcon size={14} />{/if}
            </span>
            {#if checked}
              <label
                class={[
                  "absolute inset-0 z-1 grid cursor-pointer place-items-center transition-opacity",
                  !chosen && "opacity-0 group-focus-within/row:opacity-100 pointer-fine:group-hover/row:opacity-100",
                ]}
              >
                <Checkbox
                  aria-label={`Select ${name}`}
                  checked={chosen}
                  onCheckedChange={(value) => check(key, value === true)}
                />
              </label>
            {/if}
          </span>
        {/if}
        <span class="min-w-0">
          <span class="block truncate font-medium">{name}</span>
          {#if entry?.other_title}
            <span class="mt-0.5 block truncate text-meta text-text-muted @max-xl:hidden">{entry.other_title}</span>
          {/if}
          {#if entry}
            <span class="mt-0.5 block truncate text-meta text-text-muted @xl:hidden">
              {[source && sourceName(source), kind, date].filter(Boolean).join(" \u00b7 ")}
            </span>
          {/if}
        </span>
      </span>
      {#if columns.source}
        <span
          role="cell"
          class="flex min-w-0 items-center gap-2 text-text-secondary @max-xl:hidden"
        >
          {#if source}
            <SourceTile
              {source}
              size="sm"
            /><span
              aria-hidden="true"
              class="hidden truncate @3xl:inline"
            >
              {sourceName(source)}
            </span>
          {/if}
        </span>
      {/if}
      {#if columns.kind}
        <span
          role="cell"
          class="truncate text-text-secondary @max-xl:hidden"
        >
          {kind}
        </span>
      {/if}
      {#if columns.contains}
        <span
          role="cell"
          class="text-text-secondary tabular-nums @max-xl:hidden"
        >
          {contains}
        </span>
      {/if}
      {#if columns.date}
        <span
          role="cell"
          class="truncate text-text-secondary tabular-nums @max-xl:hidden"
        >
          {date}
        </span>
      {/if}
      <span
        role="cell"
        class="flex h-full min-w-0 items-center gap-2.5"
      >
        {#if match}
          {@render comparison(match, !!open)}
        {:else if mapped.length && !comparing}
          <!-- Lies over the row's own link, so that every source shows its name on hover. -->
          <a
            {href}
            tabindex="-1"
            data-sveltekit-reset="false"
            class="relative flex gap-1.5 pointer-fine:z-1"
          >
            {#each mapped as { source, covered } (source)}
              <SourceTile
                {source}
                {covered}
              />
            {/each}
          </a>
        {:else}
          <span class="text-meta text-text-disabled">Not mapped</span>
        {/if}
      </span>
      <span
        role="cell"
        class="flex justify-center"
      >
        {#if open}
          <IconButton
            class="relative z-1 text-text-muted"
            size="sm"
            variant="ghost"
            icon={FolderOpen}
            label={`Open ${name}`}
            href={open}
          />
        {/if}
      </span>
    </ListRow>
  {/each}
</div>

{#snippet comparison({ entries, there, title, covered, continues: [above, below] }: Match, parent: boolean)}
  {const name = $derived(
    entries.length > 1 ? `${entries.length} entries` : title || entries[0].title || entries[0].reference,
  )}
  {const again = $derived(!parent && above)}
  <span class={["relative flex h-full shrink-0 items-center", several ? "w-14" : "w-6"]}>
    {#if again}
      <span class={["absolute left-3 w-px bg-border-strong", below ? "inset-y-0" : "top-0 h-1/2"]}></span>
    {:else}
      <span class="flex -space-x-2">
        {#each entries.slice(0, 3) as entry}
          <Artwork
            {entry}
            width="w-6"
          />
        {/each}
      </span>
    {/if}
  </span>
  {#if entries.length === 1}
    <span class={["shrink-0 text-meta text-accent tabular-nums", positions]}>{there}</span>
  {/if}
  <span class={["min-w-0 truncate", again && !title ? "text-text-muted" : "font-medium"]}>{name}</span>
  {#if covered[0] < covered[1]}
    <span class="ml-auto shrink-0 pl-2 text-meta text-warning tabular-nums">{covered[0]} of {covered[1]}</span>
  {/if}
{/snippet}
