<script lang="ts">
import { goto } from "$app/navigation";
import { page } from "$app/state";
import GitCompareArrows from "@lucide/svelte/icons/git-compare-arrows";
import Plus from "@lucide/svelte/icons/plus";
import Unlink from "@lucide/svelte/icons/unlink";
import { Button, Chip, EmptyState, Notice, Panel, SectionHeading } from "@trakkin/svelte";
import { joined } from "@trakkin/svelte/format";
import { getErrorMessage } from "#/lib/api/client.ts";
import { dismissPartlyMapped, type EntryDetails, type PartlyMappedEntry } from "#/lib/api/generated/client.ts";
import SignInPrompt from "#/lib/components/account/SignInPrompt.svelte";
import { matches, outline, select, sourceOf, written, type Node } from "#/lib/components/catalog/outline.ts";
import Inspector from "#/lib/components/layout/Inspector.svelte";
import PagedList from "#/lib/components/layout/PagedList.svelte";
import PairHeader from "#/lib/components/mappings/PairHeader.svelte";
import PairTable from "#/lib/components/mappings/PairTable.svelte";
import Search from "#/lib/components/search/Search.svelte";
import { mayCompose, openComposer } from "#/lib/state/compose.ts";
import { withParams } from "#/lib/state/location.ts";
import LeftOver from "#/routes/contribute/partly-mapped/LeftOver.svelte";
import type { PageProps as Props } from "./$types";

let { data }: Props = $props();

const operator = "<=>";

const { partlyMapped, opened } = $derived(data);
const back = $derived(withParams(page.url, { selected: null }));
const selected = $derived(page.url.searchParams.get("selected") ?? "");
const rows = $derived(
  partlyMapped.pairs.map(({ version, mapped, left, right }) => ({
    key: version,
    href: withParams(page.url, { selected: version }),
    left: describe(left),
    right: describe(right),
    operator,
    note: `${mapped} mapped`,
  })),
);
const index = $derived(rows.findIndex(({ key }) => key === selected));
const sides = $derived(
  opened ? [opened.left, opened.right].map((details) => ({ details, root: outline(details) })) : [],
);
let chosen = $derived<Node[][]>(sides.map(() => []));
const compose = $derived.by(() => {
  if (!chosen.length || chosen.some((nodes) => !nodes.length)) return null;
  const [left, right] = sides.map(({ details }, side) => write(details, chosen[side]));
  return { left, right };
});
let pending = $state(false);
let failure = $state("");
let prompting = $state(false);

$effect(() => {
  void data;
  failure = "";
});

function describe({ entry, count, total, places }: PartlyMappedEntry) {
  return [{ entry, detail: joined(`${count} of ${total} left`, written(places)) }];
}

function write({ entry, views, view }: EntryDetails, nodes: Node[]) {
  return select(
    entry.reference,
    views.find(({ key }) => key === view),
    nodes,
  );
}

async function dismiss(version: string, next: string) {
  if (!data.account) {
    prompting = true;
    return;
  }
  if (pending) return;
  pending = true;
  failure = "";
  try {
    await dismissPartlyMapped({ csrf: data.account.csrf, version });
    if (opened?.pair.version === version) await goto(next, { replace: true, refreshAll: true });
  } catch (cause) {
    if (opened?.pair.version === version) failure = getErrorMessage(cause);
  } finally {
    pending = false;
  }
}
</script>

<Search
  label="Partly mapped"
  hints={partlyMapped.search_hints}
/>
{#if partlyMapped.error}
  <Notice
    banner
    tone="warning"
  >
    {partlyMapped.error}
  </Notice>
{:else}
  <PagedList
    label="Results pagination"
    count={rows.length}
    limit={data.limit}
    total={partlyMapped.total}
    {back}
    next={partlyMapped.next}
    pinned={!!selected}
  >
    {#if rows.length}
      <PairTable
        label="Mapped, with parts left over on both sides"
        {rows}
        {selected}
      />
    {:else}
      <EmptyState
        class="h-full"
        icon={Unlink}
        title="Nothing is partly mapped"
        description="The list is updated each time discovery runs."
      />
    {/if}
  </PagedList>
{/if}

{#if opened}
  {const { pair, left, right } = $derived(opened)}
  {const known = $derived(
    matches(sides[0].root, sourceOf(right.entry.reference)).find(({ to }) => to === right.entry.reference),
  )}
  {#snippet actions()}
    {#if failure}<Notice>{failure}</Notice>{/if}
    <span class="mr-auto text-label text-text-secondary tabular-nums">
      {chosen.map(({ length }) => length).join(" and ")} selected
    </span>
    <Button
      disabled={pending}
      onclick={() => dismiss(pair.version, rows[index + 1]?.href ?? back)}
    >
      Dismiss
    </Button>
    <Button
      variant="primary"
      icon={Plus}
      disabled={!compose}
      onclick={() => compose && openComposer(compose)}
    >
      New mapping
    </Button>
  {/snippet}
  {#key pair}
    <Inspector
      title="Partly mapped"
      {back}
      {rows}
      {index}
      edit={mayCompose() ? compose : null}
      actions={mayCompose() ? actions : undefined}
    >
      <PairHeader
        left={[{ entry: left.entry }]}
        right={[{ entry: right.entry }]}
        {operator}
      />
      {#if known}
        <section class="space-y-2">
          <SectionHeading
            level={3}
            icon={GitCompareArrows}
          >
            Already mapped
            <Chip size="xs">{pair.mapped}</Chip>
          </SectionHeading>
          <Panel class="grid grid-cols-2 divide-x divide-border-subtle text-label">
            <p class="px-3 py-2 wrap-anywhere">{known.here}</p>
            <p class="px-3 py-2 wrap-anywhere">{known.there}</p>
          </Panel>
        </section>
      {/if}
      <section class="space-y-2">
        <SectionHeading
          level={3}
          icon={Unlink}
        >
          Left over
        </SectionHeading>
        {#if mayCompose()}
          <p class="text-label text-text-muted">
            Select what belongs together on both sides. Hold Shift to select a range.
          </p>
        {/if}
        <LeftOver
          sides={sides.map(({ details, root }) => ({ reference: details.entry.reference, root }))}
          bind:chosen
        />
      </section>
    </Inspector>
  {/key}
{/if}

{#if prompting}
  <SignInPrompt onclose={() => (prompting = false)} />
{/if}
