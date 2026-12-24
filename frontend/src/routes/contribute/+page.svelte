<script lang="ts">
import { goto } from "$app/navigation";
import { resolve } from "$app/paths";
import { page } from "$app/state";
import GitCompareArrows from "@lucide/svelte/icons/git-compare-arrows";
import ListChecks from "@lucide/svelte/icons/list-checks";
import Pencil from "@lucide/svelte/icons/pencil";
import Plus from "@lucide/svelte/icons/plus";
import Unlink from "@lucide/svelte/icons/unlink";
import X from "@lucide/svelte/icons/x";
import { Button, Checkbox, IconButton, Notice, PageFrame, SectionHeading, Tabs } from "@trakkin/svelte";
import { getErrorMessage } from "#/lib/api/client.ts";
import { decideSuggestion, type SuggestionAction } from "#/lib/api/generated/client.ts";
import SignInPrompt from "#/lib/components/account/SignInPrompt.svelte";
import Correspondence from "#/lib/components/catalog/Correspondence.svelte";
import EntryDetails from "#/lib/components/catalog/EntryDetails.svelte";
import Inspector from "#/lib/components/catalog/Inspector.svelte";
import Related from "#/lib/components/catalog/Related.svelte";
import Results from "#/lib/components/catalog/Results.svelte";
import Search from "#/lib/components/search/Search.svelte";
import { composeLink } from "#/lib/state/compose.ts";
import { searchScope } from "#/lib/state/pagination.ts";
import type { PageProps as Props } from "./$types";

let { data }: Props = $props();

const queue = $derived(data.queue);
const edit = $derived(queue.entity?.compose ?? queue.edit);
const catalog = $derived(queue.kind === "unmapped");
const suggestions = resolve("contribute");
const unmapped = resolve("contribute?queue=unmapped");
const base = $derived(catalog ? unmapped : suggestions);
const index = $derived(queue.rows.findIndex((row) => row.key === queue.selected));
const choices = $derived(queue.selectable);
let checked = $state<string[]>([]);
const onPage = $derived(checked.filter((key) => choices.includes(key)));
const otherPages = $derived(checked.filter((key) => !choices.includes(key)));
const available = $derived(Math.min(choices.length, queue.capacity - otherPages.length));
const selectionKey = $derived(`${searchScope(new URL(queue.back, page.url.href))}:${queue.draft_version}`);
let pending = $state(false);
let failure = $state("");
let prompting = $state(false);

$effect(() => {
  void selectionKey;
  checked = [];
});

$effect(() => {
  void queue;
  failure = "";
});

async function decide(action: SuggestionAction, batch = false) {
  if (!data.account) {
    prompting = true;
    return;
  }
  const proposals = batch ? checked : [queue.selected];
  if (pending || !proposals.length) return;
  const current = queue;
  pending = true;
  failure = "";
  try {
    await decideSuggestion({ action, csrf: data.account.csrf, proposals, version: queue.draft_version });
    if (queue !== current) return;
    if (action === "dismiss") checked = checked.filter((key) => key !== current.selected);
    await goto(batch ? resolve("changes?preview=true") : (current.skip ?? current.back), {
      replace: true,
      refreshAll: true,
    });
  } catch (e) {
    if (queue === current) failure = getErrorMessage(e);
  } finally {
    pending = false;
  }
}
</script>

{#snippet selection(row: (typeof queue.rows)[number] | null, position: number)}
  {#if row}
    <Checkbox
      aria-label={`Select suggestion ${position + 1}`}
      checked={checked.includes(row.key)}
      disabled={pending ||
        !choices.includes(row.key) ||
        (!checked.includes(row.key) && checked.length >= queue.capacity)}
      onCheckedChange={(value) => (checked = value ? [...checked, row.key] : checked.filter((key) => key !== row.key))}
    />
  {:else}
    <Checkbox
      aria-label={`Select up to ${available} suggestions on this page`}
      checked={!!available && onPage.length === available}
      indeterminate={onPage.length > 0 && onPage.length < available}
      disabled={pending || !available}
      onCheckedChange={(value) => (checked = value ? [...otherPages, ...choices.slice(0, available)] : otherPages)}
    />
  {/if}
{/snippet}

{#snippet batchActions()}
  <div class="control-group">
    <IconButton
      icon={X}
      variant="ghost"
      size="sm"
      label="Clear selection"
      disabled={pending}
      onclick={() => (checked = [])}
    />
    <span class="hidden tabular-nums sm:inline">
      {checked.length} selected &middot; {queue.capacity} draft slots available
    </span>
    <Button
      size="sm"
      variant="primary"
      aria-label="Stage and review"
      loading={pending}
      onclick={() => decide("accept", true)}
    >
      <span class="sm:hidden">Stage {checked.length}</span><span class="hidden sm:inline">Stage and review</span>
    </Button>
  </div>
{/snippet}

<PageFrame title="Contribute">
  <Tabs.Navigation
    label="Contribute"
    current={base}
    items={[
      { label: "Suggestions", href: suggestions },
      { label: "No direct mapping", href: unmapped },
    ]}
  >
    <Search
      label={catalog ? "Catalog" : "Suggestions"}
      hints={queue.search_hints}
      {base}
    />
  </Tabs.Navigation>
  {#if index < 0}
    {#each queue.statuses as status}
      <Notice
        banner
        tone="warning"
      >
        {status}
      </Notice>
    {/each}
  {/if}
  {#if failure && index < 0}<Notice banner>{failure}</Notice>{/if}
  <Results
    rows={queue.rows}
    selection={choices.length && queue.capacity ? selection : undefined}
    selected={queue.selected}
    back={queue.back}
    next={queue.next}
    actions={checked.length ? batchActions : undefined}
    {catalog}
    empty={catalog ? "No unmapped entries" : "No pending suggestions"}
  />
</PageFrame>

{#if index >= 0}
  {#key queue}
    <Inspector
      title={catalog ? "Review entry" : "Review suggestion"}
      back={queue.back}
      rows={queue.rows}
      {index}
      previous={queue.previous}
      next={queue.skip}
      {edit}
    >
      {#if queue.entity}
        <EntryDetails
          entity={queue.entity}
          status={queue.statuses.join(" ")}
        />
      {:else if queue.view}
        {#if !queue.acceptable}
          <Notice tone="warning">
            This suggestion is out of date. You can dismiss it or wait for the next refresh.
          </Notice>
        {/if}
        <Correspondence
          view={queue.view}
          preview={queue.preview}
        >
          {#if queue.statuses.length || queue.evidence.length}
            <section class="space-y-2">
              <SectionHeading
                level={3}
                icon={ListChecks}
              >
                Match evidence
              </SectionHeading>
              <p class="text-label wrap-anywhere text-text-secondary">{queue.statuses.join(" \u00b7 ")}</p>
              {#each queue.evidence as rule}<pre class="code-block text-label">{rule}</pre>{/each}
            </section>
          {/if}
        </Correspondence>
        {#if queue.preview?.mappings.length}
          <Related
            title="Existing mappings"
            icon={GitCompareArrows}
            rows={queue.preview.mappings}
          />
        {/if}
      {/if}
      {#snippet actions()}
        {#if failure}
          <Notice>{failure}</Notice>
        {/if}
        {#if data.account || data.sign_in}
          {#if catalog && edit}
            <Button
              variant="primary"
              icon={Plus}
              {...composeLink(edit)}
            >
              New mapping
            </Button>
          {:else if !catalog}
            {#if edit}
              <div class="control-group mr-auto">
                <IconButton
                  icon={Pencil}
                  label="Edit mapping"
                  title="Edit mapping (e)"
                  aria-keyshortcuts="e"
                  {...composeLink(edit)}
                />
                {#if queue.negative}
                  <IconButton
                    icon={Unlink}
                    label="Create negative assertion"
                    title="Draft a negative assertion for this match"
                    {...composeLink(queue.negative)}
                  />
                {/if}
              </div>
            {/if}
            <div class="control-group">
              <Button
                disabled={pending}
                onclick={() => decide("dismiss")}
              >
                Dismiss
              </Button>
              {#if queue.acceptable}
                <Button
                  variant="primary"
                  aria-label={queue.skip ? "Accept & next" : "Accept"}
                  disabled={pending}
                  onclick={() => decide("accept")}
                >
                  Accept
                </Button>
              {/if}
            </div>
          {/if}
        {/if}
      {/snippet}
    </Inspector>
  {/key}
{/if}

{#if prompting}
  <SignInPrompt onclose={() => (prompting = false)} />
{/if}
