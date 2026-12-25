<script lang="ts">
import { goto } from "$app/navigation";
import { resolve } from "$app/paths";
import { page } from "$app/state";
import FilePenLine from "@lucide/svelte/icons/file-pen-line";
import Pencil from "@lucide/svelte/icons/pencil";
import { AlertDialog, Button, EmptyState, Notice, PageToolbar } from "@trakkin/svelte";
import { countLabel } from "@trakkin/svelte/format";
import { getErrorMessage } from "#/lib/api/client.ts";
import { discardDraft } from "#/lib/api/generated/client.ts";
import Inspector from "#/lib/components/layout/Inspector.svelte";
import PagedList from "#/lib/components/layout/PagedList.svelte";
import { describe } from "#/lib/components/mappings/pair.ts";
import PairTable from "#/lib/components/mappings/PairTable.svelte";
import { composeLink } from "#/lib/state/compose.ts";
import { withParams } from "#/lib/state/location.ts";
import { currentPage, pageLimit } from "#/lib/state/pagination.ts";
import ChangePanel from "#/routes/changes/ChangePanel.svelte";
import type { PageProps as Props } from "./$types";

let { data }: Props = $props();

const { draft, opened } = $derived(data);
const selected = $derived(opened?.key ?? "");
const all = $derived(
  draft.changes.map(({ key, change, pair, findings }) => ({
    key,
    href: withParams(page.url, { selected: key }),
    change,
    ...(pair ? { ...describe(pair), operator: pair.operator } : { left: [], right: [], operator: "" }),
    warnings: findings,
  })),
);
const index = $derived(all.findIndex(({ key }) => key === selected));
const limit = $derived(pageLimit(page.url, "draft"));
const pageIndex = $derived(currentPage(page.url, limit, all.length, index));
const rows = $derived(all.slice(pageIndex * limit, (pageIndex + 1) * limit));
const back = $derived(withParams(page.url, { selected: null, page: pageIndex ? String(pageIndex) : null }));
let clearing = $state(false);
let pending = $state(false);
let failure = $state("");

$effect(() => {
  void data;
  failure = "";
});

async function discard(key: string | undefined, next: string) {
  if (!data.account || pending) return;
  pending = true;
  failure = "";
  try {
    await discardDraft({ csrf: data.account.csrf, version: draft.version, key });
    clearing = false;
    await goto(next, { replace: true, refreshAll: true });
  } catch (cause) {
    failure = getErrorMessage(cause);
  } finally {
    pending = false;
  }
}
</script>

{#if all.length || draft.updates}
  <PageToolbar label="Draft">
    <div class="flex flex-wrap items-center gap-2">
      <p class="min-w-0 grow text-label text-text-secondary">
        {countLabel(all.length, "change")}
        {#if draft.updates}for pull request #{draft.updates}{/if}
      </p>
      <Button
        variant="ghost"
        onclick={() => (clearing = true)}
      >
        {all.length ? "Discard all" : "Stop editing"}
      </Button>
      {#if all.length}
        <Button
          variant="primary"
          href={resolve("changes/preview")}
        >
          Review and submit
        </Button>
      {/if}
    </div>
  </PageToolbar>
{/if}
{#if failure && !opened && !clearing}<Notice banner>{failure}</Notice>{/if}
<PagedList
  label="Draft pagination"
  count={rows.length}
  {limit}
  total={all.length}
  {back}
  pinned={!!selected}
>
  {#if rows.length}
    <PairTable
      label="Mapping"
      {rows}
      {selected}
    />
  {:else}
    <EmptyState
      class="h-full"
      title="Your draft is empty"
      description="Mappings you add, change or remove are collected here until you submit them."
      icon={FilePenLine}
    >
      {#snippet actions()}
        <Button
          {...composeLink({})}
          variant="primary"
        >
          New mapping
        </Button>
        <Button href={resolve("contribute")}>Review suggestions</Button>
      {/snippet}
    </EmptyState>
  {/if}
</PagedList>

{#if opened}
  {const edit = $derived(opened.after === null ? null : { draft: opened.key })}
  {#snippet actions()}
    {#if failure}<Notice>{failure}</Notice>{/if}
    <Button
      variant="danger"
      loading={pending}
      onclick={() => discard(opened.key, all[index + 1]?.href ?? back)}
    >
      Discard
    </Button>
    {#if edit}
      <Button
        {...composeLink(edit)}
        icon={Pencil}
        variant="primary"
      >
        Edit mapping
      </Button>
    {/if}
  {/snippet}
  {#key opened.key}
    <Inspector
      title="Change"
      {back}
      rows={all}
      {index}
      {edit}
      {actions}
    >
      <ChangePanel details={opened} />
    </Inspector>
  {/key}
{/if}

<AlertDialog.Root bind:open={clearing}>
  <AlertDialog.Confirm
    title={all.length ? "Discard all changes?" : "Stop editing this pull request?"}
    confirmLabel={all.length ? "Discard all" : "Stop editing"}
    busy={pending}
    error={failure}
    onconfirm={() => discard(undefined, resolve("changes"))}
  >
    {#if draft.updates}
      Pull request #{draft.updates} stays as it was last submitted.
    {:else}
      This removes {countLabel(all.length, "change")} from your draft.
    {/if}
  </AlertDialog.Confirm>
</AlertDialog.Root>
