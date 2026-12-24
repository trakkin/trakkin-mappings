<script lang="ts">
import { goto } from "$app/navigation";
import { page } from "$app/state";
import BookOpen from "@lucide/svelte/icons/book-open";
import GitCompareArrows from "@lucide/svelte/icons/git-compare-arrows";
import Hash from "@lucide/svelte/icons/hash";
import Link2 from "@lucide/svelte/icons/link-2";
import Tags from "@lucide/svelte/icons/tags";
import { FilterSearch, type FilterEditor } from "@trakkin/svelte";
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

type Props = { hints: SearchHints; base: string; label: string };
let { hints, base, label: searchLabel }: Props = $props();

const schema = $derived(readSchema(hints));
const saved = $derived(restore(page.url.searchParams.get("filter") ?? "", schema));
const filters = $derived(saved?.filters ?? []);
let term = $derived(page.url.searchParams.get("q") ?? "");
const icons = new Map([
  ["Catalog", BookOpen],
  ["Identifiers", Hash],
  ["Mapping", GitCompareArrows],
  ["Endpoints", Link2],
]);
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

function apply(items: Filter[] = filters, mode: Mode = saved?.match ?? "all") {
  const url = new URL(base, page.url.href);
  if (term) url.searchParams.set("q", term);
  const encoded = encode(items, mode, schema.limits);
  if (encoded) url.searchParams.set("filter", encoded);
  void goto(url, { reset: false });
}
</script>

<FilterSearch
  label={searchLabel}
  submitLabel="Run search"
  placeholder="Title or reference"
  text={term}
  {editor}
  fields={schema.fields}
  match={saved?.match ?? "all"}
  filters={saved?.filters ?? null}
  oninput={(value) => (term = value)}
  onsubmit={() => apply()}
  onfilter={apply}
/>
