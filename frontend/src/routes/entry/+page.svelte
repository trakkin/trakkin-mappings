<script lang="ts">
import { goto } from "$app/navigation";
import { resolve } from "$app/paths";
import { page } from "$app/state";
import Info from "@lucide/svelte/icons/info";
import ListTree from "@lucide/svelte/icons/list-tree";
import Plus from "@lucide/svelte/icons/plus";
import {
  Button,
  EmptyState,
  FilterSwitch,
  IconButton,
  Notice,
  PageFrame,
  PageToolbar,
  Select,
  Trail,
} from "@trakkin/svelte";
import { joined } from "@trakkin/svelte/format";
import CatalogTable, { type CatalogRow } from "#/lib/components/catalog/CatalogTable.svelte";
import EntryInspector from "#/lib/components/catalog/EntryInspector.svelte";
import {
  covered,
  leaves,
  leavesWithin,
  matches,
  outline,
  period,
  select,
  sourcesWithin,
  type Node,
} from "#/lib/components/catalog/outline.ts";
import PagedList from "#/lib/components/layout/PagedList.svelte";
import SelectionBar from "#/lib/components/layout/SelectionBar.svelte";
import MappingInspector from "#/lib/components/mappings/MappingInspector.svelte";
import { composeLink, mayCompose } from "#/lib/state/compose.ts";
import { latestSearch } from "#/lib/state/explore.ts";
import { withParams } from "#/lib/state/location.ts";
import { currentPage, pageLimit } from "#/lib/state/pagination.ts";
import CompareMenu from "#/routes/entry/CompareMenu.svelte";
import { entrySelection, locate } from "#/routes/entry/location.ts";
import PartInspector from "#/routes/entry/PartInspector.svelte";
import type { PageProps as Props } from "./$types";

let { data }: Props = $props();

const { details, mapping } = $derived(data);
const { entry, views } = $derived(details);
const view = $derived(views.find(({ key }) => key === details.view));
const params = $derived(page.url.searchParams);
const compare = $derived(params.get("compare") ?? "");
const flat = $derived(params.has("flat"));
const root = $derived(outline(details));
const { steps, current, selected, part, above } = $derived(locate(root, page.url));
const mapped = $derived(sourcesWithin(root));

const parts = $derived(flat ? leavesWithin(current) : current.children.map((node) => ({ node, above: [] })));
const links = $derived(
  parts.map(({ node, above }) => {
    const key = [...above, node.label].join("/");
    return { key, href: withParams(page.url, { selected: key, mapping: null }) };
  }),
);
const limit = $derived(pageLimit(page.url, "entry"));
const index = $derived(links.findIndex(({ key }) => key === selected));
const pageIndex = $derived(currentPage(page.url, limit, parts.length, index));
const back = $derived(
  withParams(page.url, { selected: null, mapping: null, page: pageIndex ? String(pageIndex) : null }),
);
const rows = $derived(
  links.slice(pageIndex * limit, (pageIndex + 1) * limit).map((link, i): CatalogRow => {
    const position = pageIndex * limit + i;
    const { node, above } = parts[position];
    return {
      ...link,
      open: node.children.length ? step([...steps.slice(1), node]) : undefined,
      number: node.value.length < 6 ? node.value : undefined,
      name: node.name,
      kind: flat ? joined(...above) : node.kind,
      contains: node.children.length ? leaves(node).length : undefined,
      date: period(node),
      mapped: mapped.flatMap((source) => {
        const reached = covered(node, source);
        return reached[0] ? { source, covered: reached } : [];
      }),
      match: compare ? match(node, position) : undefined,
    };
  }),
);
const columns = $derived({
  ...(flat ? { kind: "Inside" } : new Set(current.children.map(({ kind }) => kind)).size > 1 && { kind: "Type" }),
  ...(parts.some(({ node }) => node.children.length) && { contains: "Contains" }),
  ...(parts.some(({ node }) => period(node)) && { date: "Date" }),
});
const crumbs = $derived([
  { label: "Explore", href: latestSearch.read() ?? resolve("") },
  ...steps.map((node, i) => ({ label: node.name, href: step(steps.slice(1, i + 1)) })),
]);

const scope = $derived(JSON.stringify([entry.reference, details.view, params.get("path"), flat]));
let checked = $state<string[]>([]);
const chosen = $derived(parts.filter((_, i) => checked.includes(links[i].key)).map(({ node }) => node));

$effect(() => {
  void scope;
  checked = [];
});

function step(nodes: Node[]) {
  const path = nodes.map(({ label }) => label).join("/");
  return withParams(page.url, { path, flat: null, page: null, selected: null, mapping: null });
}

function match(node: Node, position: number): CatalogRow["match"] {
  const lines = matches(node, compare);
  if (!lines.length) return;
  const leadsTo = (other?: Node) => (other?.children.length ? undefined : other?.links.get(compare)?.[0].to);
  const continues = (other?: Node) => !!leadsTo(node) && leadsTo(other) === leadsTo(node);
  return {
    entries: lines.map(({ to }) => details.entries[to]),
    there: lines[0].there,
    title: lines.length === 1 ? lines[0].title : null,
    covered: covered(node, compare),
    continues: [continues(parts[position - 1]?.node), continues(parts[position + 1]?.node)],
  };
}

function open(changes: Record<string, string | null>) {
  void goto(withParams(page.url, { selected: null, mapping: null, page: null, ...changes }), { reset: false });
}
</script>

{#snippet batch()}
  <SelectionBar onclear={() => (checked = [])}>
    <span class="tabular-nums">{checked.length} selected</span>
    <Button
      {...composeLink({ left: select(entry.reference, view, chosen) })}
      size="sm"
      variant="primary"
      icon={Plus}
    >
      New mapping
    </Button>
  </SelectionBar>
{/snippet}

{#snippet comparison()}
  <CompareMenu
    sources={mapped}
    source={compare}
    onselect={(source) => open({ compare: source })}
  />
{/snippet}

<PageFrame
  title="Explore"
  documentTitle={root.name}
>
  <PageToolbar label="Catalog navigation">
    <div class="flex min-h-8 min-w-0 flex-wrap items-center gap-2">
      <Trail
        class="min-w-40"
        label="Catalog hierarchy"
        {crumbs}
      />
      {#if views.length > 1}
        <Select
          ariaLabel="Order"
          class="w-36"
          controlSize="sm"
          value={details.view}
          items={views.map(({ key, label }) => ({ value: key, label }))}
          onValueChange={(key) => open({ view: key, path: null })}
        />
      {/if}
      {#if flat || current.children.some(({ children }) => children.length)}
        <FilterSwitch
          label="Flatten"
          checked={flat}
          onCheckedChange={(on) => open({ flat: on ? "1" : null })}
        />
      {/if}
      <IconButton
        icon={Info}
        label="Details"
        href={withParams(page.url, { selected: entrySelection, mapping: null })}
        data-sveltekit-reset="false"
      />
    </div>
  </PageToolbar>
  {#if details.incomplete}
    <Notice
      banner
      tone="warning"
    >
      Some parts of this entry couldn't be read, so this list may be incomplete.
    </Notice>
  {/if}
  <PagedList
    label="Parts pagination"
    count={rows.length}
    {limit}
    total={parts.length}
    {back}
    pinned={!!selected}
    actions={checked.length ? batch : undefined}
  >
    {#if rows.length}
      <CatalogTable
        label="Parts"
        {rows}
        {selected}
        {columns}
        comparing={!!compare}
        mapped={mapped.length ? comparison : undefined}
        bind:checked={() => (mayCompose() ? checked : undefined), (value) => (checked = value ?? [])}
      />
    {:else}
      <EmptyState
        class="h-full"
        icon={ListTree}
        title="No parts"
        description="This entry isn't divided into parts."
      />
    {/if}
  </PagedList>
</PageFrame>

{#if selected === entrySelection}
  <EntryInspector
    title="Catalog entry"
    opened={{ details, mapping }}
    {back}
  />
{:else if part && mapping}
  <MappingInspector
    {entry}
    to={details.entries[mapping.line.to]}
    {mapping}
  />
{:else if part}
  {#key selected}
    <PartInspector
      {details}
      {root}
      {part}
      {above}
      {back}
      rows={links}
      {index}
    />
  {/key}
{/if}
