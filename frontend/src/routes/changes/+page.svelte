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
import Patch from "$/routes/changes/Patch.svelte";
import { goto } from "$app/navigation";
import { resolve } from "$app/paths";
import { GitPullRequest, Pencil } from "@lucide/svelte";
import { Button, Chip, EmptyState, Notice, PageFrame, SectionHeading } from "@trakkin/svelte";

let { data }: Props = $props();

const view = $derived(data.changes);
const previewLink = $derived(`${view.back}&preview=true`);
const selected = $derived(view.selected === null ? undefined : view.drafts[view.selected]);
const edit = $derived(selected?.after ? { staged: selected.key } : null);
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
    {#if view.error}
      <Notice>{view.error}</Notice>
    {/if}
    {#each view.findings as finding}
      <Notice tone="warning">{finding}</Notice>
    {/each}
  </div>
  {#if view.draft_count || view.preview}
    <div class="page-gutter control-group shrink-0 flex-wrap border-b border-border-subtle py-(--toolbar-padding)">
      <SectionHeading>Staged mappings</SectionHeading>
      <Chip>{view.draft_count}</Chip>
      {#if view.preview}
        <Button
          class="ml-auto"
          href={view.back}>Back to draft</Button
        >
      {:else}
        <Button
          class="ml-auto"
          href={previewLink}
          variant="primary">Validate and inspect patch</Button
        >
      {/if}
    </div>
  {/if}
  {#if !view.preview}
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
            <Chip>{draft.action}</Chip>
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
              <Button href={resolve("/contribute")}>Review suggestions</Button>
            {/snippet}</EmptyState
          >
        {/each}
      </div>
    </PagedList>
  {:else}
    <div
      data-page-scroll
      class="page-gutter min-h-0 flex-1 space-y-(--section-gap) overflow-auto py-(--section-gap)"
    >
      <Patch patch={view.preview} />
    </div>
  {/if}
  {#if selected && view.selected !== null}
    {#key selected.key}
      <Inspector
        title="Staged change"
        back={view.back}
        rows={view.drafts}
        index={view.selected}
        {edit}
      >
        {#if "pair" in selected.content}
          <PairDetails
            pair={selected.content.pair}
            label={selected.action}
          />
        {:else}
          <Chip>{selected.action}</Chip>
          <Result content={selected.content} />
        {/if}
        {#if selected.before}
          <MappingRecord
            title="Before"
            text={selected.before}
          />
        {/if}
        {#if selected.after}
          <MappingRecord
            title="After"
            text={selected.after}
          />
        {/if}
        {#if failure}
          <Notice>{failure}</Notice>
        {/if}
        {#snippet actions()}
          {#if edit}
            <Button
              class="mr-auto"
              icon={Pencil}
              {...composeLink(edit)}>Edit mapping</Button
            >
          {/if}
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
