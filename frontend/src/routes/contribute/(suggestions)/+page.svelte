<script lang="ts">
import { goto } from "$app/navigation";
import { resolve } from "$app/paths";
import { page } from "$app/state";
import Lightbulb from "@lucide/svelte/icons/lightbulb";
import Pencil from "@lucide/svelte/icons/pencil";
import Unlink from "@lucide/svelte/icons/unlink";
import { Button, EmptyState, IconButton, Notice } from "@trakkin/svelte";
import { getErrorMessage } from "#/lib/api/client.ts";
import { decideSuggestions, type SuggestionAction } from "#/lib/api/generated/client.ts";
import SignInPrompt from "#/lib/components/account/SignInPrompt.svelte";
import Inspector from "#/lib/components/layout/Inspector.svelte";
import PagedList from "#/lib/components/layout/PagedList.svelte";
import SelectionBar from "#/lib/components/layout/SelectionBar.svelte";
import PairTable from "#/lib/components/mappings/PairTable.svelte";
import Search from "#/lib/components/search/Search.svelte";
import { composeLink, mayCompose } from "#/lib/state/compose.ts";
import { withParams } from "#/lib/state/location.ts";
import { searchScope } from "#/lib/state/pagination.ts";
import SuggestionPanel from "#/routes/contribute/(suggestions)/SuggestionPanel.svelte";
import type { PageProps as Props } from "./$types";

let { data }: Props = $props();

const { suggestions, opened } = $derived(data);
const { pairs, capacity } = $derived(suggestions);
const back = $derived(withParams(page.url, { selected: null }));
const selected = $derived(page.url.searchParams.get("selected") ?? "");
const rows = $derived(
  pairs.map(({ left, right, operator, evidence, proposals, current }) => ({
    key: proposals[0],
    href: withParams(page.url, { selected: proposals[0] }),
    left: [{ entry: left }],
    right: [{ entry: right }],
    operator,
    note: proposals.length > 1 ? `${proposals.length} mappings` : operator === "=>" ? "part of" : "",
    reasons: evidence,
    selectable: current,
  })),
);
const index = $derived(rows.findIndex(({ key }) => key === selected));
const only = $derived(opened?.suggestion.mappings.length === 1 ? opened.suggestion.mappings[0] : undefined);
let accepted = $derived.by(() => {
  const current = opened?.suggestion.mappings.filter(({ current }) => current) ?? [];
  const eligible = current.filter(({ eligible }) => eligible);
  return (eligible.length ? eligible : current).map(({ proposal }) => proposal);
});

// The mappings of each checked pair, kept for pairs on other pages.
let checked = $state<Record<string, string[]>>({});
const batch = $derived(Object.values(checked).flat());
const scope = $derived(`${searchScope(page.url)}:${suggestions.draft_version}`);
let pending = $state(false);
let failure = $state("");
let prompting = $state(false);

$effect(() => {
  void scope;
  checked = {};
});

$effect(() => {
  void data;
  failure = "";
});

function check(keys: string[]) {
  const known = new Map(pairs.map(({ proposals }) => [proposals[0], proposals]));
  checked = Object.fromEntries(keys.map((key) => [key, known.get(key) ?? checked[key]]));
}

async function decide(action: SuggestionAction, proposals: string[], next: string) {
  if (!data.account) {
    prompting = true;
    return;
  }
  if (pending || !proposals.length) return;
  const current = suggestions;
  pending = true;
  failure = "";
  try {
    await decideSuggestions({ action, csrf: data.account.csrf, proposals, version: current.draft_version });
    if (suggestions === current) await goto(next, { replace: true, refreshAll: true });
  } catch (cause) {
    if (suggestions === current) failure = getErrorMessage(cause);
  } finally {
    pending = false;
  }
}
</script>

{#snippet batchActions()}
  <SelectionBar
    disabled={pending}
    onclear={() => (checked = {})}
  >
    <span class={["tabular-nums", batch.length > capacity && "text-warning"]}>
      {batch.length} selected{#if batch.length > capacity}, but your draft only has room for {capacity}{/if}
    </span>
    <Button
      size="sm"
      variant="primary"
      loading={pending}
      disabled={batch.length > capacity}
      onclick={() => decide("accept", batch, resolve("changes/preview"))}
    >
      Accept
    </Button>
  </SelectionBar>
{/snippet}

<Search
  label="Suggestions"
  hints={suggestions.search_hints}
/>
{#if failure && !opened}<Notice banner>{failure}</Notice>{/if}
{#if suggestions.error}
  <Notice
    banner
    tone="warning"
  >
    {suggestions.error}
  </Notice>
{:else}
  <PagedList
    label="Results pagination"
    count={rows.length}
    limit={data.limit}
    total={suggestions.total}
    {back}
    next={suggestions.next}
    pinned={!!selected || !!batch.length}
    actions={batch.length ? batchActions : undefined}
  >
    {#if rows.length}
      <PairTable
        label="Suggestion"
        reasons="Why"
        {rows}
        {selected}
        remaining={capacity - batch.length}
        bind:checked={
          () => (data.account?.can_administer ? Object.keys(checked) : undefined), (keys) => check(keys ?? [])
        }
      />
    {:else}
      <EmptyState
        class="h-full"
        icon={Lightbulb}
        title="No pending suggestions"
      />
    {/if}
  </PagedList>
{/if}

{#if opened}
  {const next = $derived(rows[index + 1]?.href ?? back)}
  {#snippet decision()}
    {#if failure}<Notice>{failure}</Notice>{/if}
    {#if only}
      <div class="control-group mr-auto">
        <IconButton
          icon={Pencil}
          label="Edit mapping"
          title="Edit mapping (e)"
          aria-keyshortcuts="e"
          {...composeLink({ suggestion: only.proposal })}
        />
        <IconButton
          icon={Unlink}
          label="Mark as not equivalent"
          {...composeLink({ suggestion: only.proposal, negative: true })}
        />
      </div>
    {/if}
    <Button
      disabled={pending}
      onclick={() => decide("dismiss", opened.pair.proposals, next)}
    >
      Dismiss
    </Button>
    {#if opened.pair.current}
      {const total = $derived(opened.pair.proposals.length)}
      <Button
        variant="primary"
        disabled={pending || !accepted.length}
        onclick={() => decide("accept", accepted, next)}
      >
        {accepted.length < total ? `Accept ${accepted.length} of ${total}` : "Accept"}
      </Button>
    {/if}
  {/snippet}
  {#key opened.pair}
    <Inspector
      title="Review suggestion"
      {back}
      {rows}
      {index}
      edit={mayCompose() && only ? { suggestion: only.proposal } : null}
      actions={mayCompose() ? decision : undefined}
    >
      <SuggestionPanel
        pair={opened.pair}
        suggestion={opened.suggestion}
        bind:accepted
      />
    </Inspector>
  {/key}
{/if}

{#if prompting}
  <SignInPrompt onclose={() => (prompting = false)} />
{/if}
