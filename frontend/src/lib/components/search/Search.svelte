<script lang="ts">
import { goto } from "$app/navigation";
import { page } from "$app/state";
import BookOpen from "@lucide/svelte/icons/book-open";
import Hash from "@lucide/svelte/icons/hash";
import Lightbulb from "@lucide/svelte/icons/lightbulb";
import Tags from "@lucide/svelte/icons/tags";
import { FilterSearch, PageToolbar, Select, type FilterEditor } from "@trakkin/svelte";
import type { SearchHints } from "#/lib/api/generated/client.ts";
import { helpText, prompt, suggestions } from "#/lib/components/search/filter-editor.ts";
import {
  editValue,
  encode,
  label,
  readSchema,
  restore,
  type Field,
  type Filter,
  type Mode,
} from "#/lib/components/search/filters.ts";
import { withParams } from "#/lib/state/location.ts";
import { sourceItems, sourceName } from "#/lib/state/sources.ts";

type Props = { label: string; hints: SearchHints; unmapped?: boolean };

let { label: searchLabel, hints, unmapped = false }: Props = $props();

const icons = new Map([
  ["Catalog", BookOpen],
  ["Identifiers", Hash],
  ["Suggestion", Lightbulb],
]);
const everything = "*";

const params = $derived(page.url.searchParams);
const schema = $derived(
  readSchema({
    ...hints,
    fields: hints.fields.map((field) => ({
      ...field,
      group: sourceName(field.group),
      options: field.options.map(([value, label]) => [value, sourceName(label)]),
    })),
  }),
);
const saved = $derived(restore(params.get("filter") ?? "", schema));
const filters = $derived(saved?.filters ?? []);
let term = $derived(params.get("q") ?? "");
const editor: FilterEditor<Field> = {
  icon: (group) => icons.get(group) ?? Tags,
  suggestions: (fields, step, input) =>
    suggestions(
      fields.filter((field) => !filters.some((item) => item.field.name === field.name)),
      step,
      input,
    ).slice(0, 60),
  filterLabel: label,
  editInput: editValue,
  placeholder: prompt,
  helpText,
  inputMode: ({ kind }) => (kind === "integer" ? "numeric" : kind === "number" ? "decimal" : "text"),
};

function search(changes: Record<string, string>) {
  void goto(withParams(page.url, { q: term, selected: null, mapping: null, cursor: null, ...changes }), {
    reset: false,
  });
}

function filter(items: Filter[], mode: Mode) {
  search({ filter: encode(items, mode, schema.limits) });
}
</script>

{#snippet source(name: string, ariaLabel: string, all: string)}
  <Select
    {ariaLabel}
    class="w-36 shrink-0 max-sm:flex-1"
    value={params.get(name) ?? everything}
    items={[{ value: everything, label: all }, ...sourceItems()]}
    onValueChange={(value) => search({ [name]: value === everything ? "" : value })}
  />
{/snippet}

<PageToolbar label="Search">
  <div class="flex flex-wrap items-center gap-2">
    {@render source("source", "Source", "All sources")}
    {#if unmapped}
      <span class="text-label text-text-muted">not mapped to</span>
      {@render source("unmapped", "Not mapped to", "Any source")}
    {/if}
    <FilterSearch
      class="min-w-48 flex-1 max-sm:basis-full"
      label={searchLabel}
      placeholder="Title or reference"
      text={term}
      {editor}
      fields={schema.fields}
      match={saved?.match ?? "all"}
      filters={saved?.filters ?? null}
      oninput={(value) => (term = value)}
      onsubmit={() => search({})}
      onfilter={filter}
    />
  </div>
</PageToolbar>
