<script lang="ts">
import { getErrorMessage } from "$/lib/api/client";
import { unstageMapping } from "$/lib/api/generated/client";
import Inspector from "$/lib/components/catalog/Inspector.svelte";
import MappingRecord from "$/lib/components/catalog/MappingRecord.svelte";
import PairDetails from "$/lib/components/catalog/PairDetails.svelte";
import Result from "$/lib/components/catalog/Result.svelte";
import PagedList from "$/lib/components/layout/PagedList.svelte";
import { composeLink } from "$/lib/state/compose";
import type { PageProps as Props } from "$/routes/changes/$types";
import { goto } from "$app/navigation";
import { resolve } from "$app/paths";
import { GitPullRequest, Pencil } from "@lucide/svelte";
import { Button, Chip, EmptyState, Notice, PageFrame, SectionHeading } from "@trakkin/svelte";

let { data }: Props = $props();

const view = $derived(data.changes);
const selected = $derived(view.selected === null ? undefined : view.drafts[view.selected]);
let pending = $state(false);
let failure = $state("");

$effect(() => {
  void view;
  failure = "";
});

async function unstage() {
  if (!data.account || !selected || pending) return;
  const current = view;
  pending = true;
  failure = "";
  try {
    await unstageMapping({ csrf: data.account.csrf, version: current.version, key: selected.key });
    if (current === view) await goto(current.back, { invalidateAll: true, replaceState: true });
  } catch (e) {
    if (current === view) failure = getErrorMessage(e);
  } finally {
    pending = false;
  }
}
</script>

<PageFrame title="Changes">
  <div class="max-h-[30%] shrink-0 space-y-2 overflow-y-auto empty:hidden">
    {#each view.findings as finding}
      <Notice tone="warning">{finding}</Notice>
    {/each}
  </div>
  {#if view.draft_count}
    <div class="page-gutter control-group shrink-0 flex-wrap border-b border-border-subtle py-(--toolbar-padding)">
      <SectionHeading>Staged mappings</SectionHeading>
      <Chip>{view.draft_count}</Chip>
    </div>
  {/if}
  <PagedList
    label="Draft pagination"
    count={view.drafts.length}
    total={view.draft_count}
    back={view.back}
    pinned={!!selected}
  >
    <div class="flex min-h-full flex-col divide-y divide-border-subtle">
      {#each view.drafts as draft (draft.key)}
        <div
          data-page-row
          class="interactive-row page-gutter flex items-center gap-2 py-1.5"
        >
          <Result
            content={draft.content}
            href={draft.href}
            selected={selected === draft}
          />
        </div>
      {:else}
        <EmptyState
          title="No staged edits"
          icon={GitPullRequest}
          fill
        >
          {#snippet actions()}
            <Button
              {...composeLink({})}
              variant="primary">New mapping</Button
            >
          {/snippet}</EmptyState
        >
      {/each}
    </div>
  </PagedList>
  {#if selected && view.selected !== null}
    {#key selected.key}
      <Inspector
        title="Staged change"
        back={view.back}
        rows={view.drafts}
        index={view.selected}
        edit={{ staged: selected.key }}
      >
        {#if "pair" in selected.content}
          <PairDetails
            pair={selected.content.pair}
            label="Staged mapping"
          />
        {:else}
          <Result content={selected.content} />
        {/if}
        <MappingRecord
          title="Mapping record"
          text={selected.text}
        />
        {#if failure}
          <Notice>{failure}</Notice>
        {/if}
        {#snippet actions()}
          <Button
            class="mr-auto"
            icon={Pencil}
            {...composeLink({ staged: selected.key })}>Edit mapping</Button
          >
          <Button
            variant="danger"
            loading={pending}
            onclick={unstage}>Unstage</Button
          >
        {/snippet}
      </Inspector>
    {/key}
  {/if}
</PageFrame>
