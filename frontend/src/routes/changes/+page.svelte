<script lang="ts">
import { goto } from "$app/navigation";
import { resolve } from "$app/paths";
import GitPullRequest from "@lucide/svelte/icons/git-pull-request";
import Pencil from "@lucide/svelte/icons/pencil";
import { AlertDialog, Button, Checkbox, Chip, EmptyState, Notice, SectionHeading } from "@trakkin/svelte";
import { getErrorMessage } from "#/lib/api/client.ts";
import { manageContribution, submitDraft, unstageMapping } from "#/lib/api/generated/client.ts";
import Inspector from "#/lib/components/layout/Inspector.svelte";
import PagedList from "#/lib/components/layout/PagedList.svelte";
import MappingRecord from "#/lib/components/mappings/MappingRecord.svelte";
import PairHeader from "#/lib/components/mappings/PairHeader.svelte";
import PairRow from "#/lib/components/mappings/PairRow.svelte";
import { composeLink } from "#/lib/state/compose.ts";
import Patch from "#/routes/changes/Patch.svelte";
import Submitted from "#/routes/changes/Submitted.svelte";
import type { PageProps as Props } from "./$types";

let { data }: Props = $props();

const view = $derived(data.changes);
const previewLink = $derived(`${view.back}&preview=true`);
const selected = $derived(view.selected === null ? undefined : view.drafts[view.selected]);
const edit = $derived(selected?.after ? { staged: selected.key } : null);
const direct = $derived(data.account?.can_administer && !view.editing);
let publishing = $state(false);
let published = $state("");
let accepted = $state(false);
let pending = $state(false);
let failure = $state("");

$effect(() => {
  void view;
  failure = "";
  accepted = false;
  publishing = false;
});

async function save(action: "unstage" | "discard" | "submit" | "publish") {
  if (!data.account || pending) return;
  const current = view;
  const draft = { csrf: data.account.csrf, version: current.version };
  pending = true;
  failure = "";
  try {
    if (action === "unstage") {
      if (!selected) return;
      await unstageMapping({ ...draft, key: selected.key });
    } else if (action === "discard") {
      if (!current.editing) return;
      await manageContribution({ ...draft, id: current.editing.id, action: "cancel" });
    } else {
      const { preview } = current;
      if (!preview || (preview.agreement && !accepted)) return;
      await submitDraft({
        ...draft,
        preview: preview.token,
        accepted_agreement: preview.agreement?.url,
        direct: action === "publish",
      });
      if (action === "publish") {
        publishing = false;
        published = preview.base_branch;
      }
    }
    if (current === view)
      await goto(
        action === "unstage"
          ? current.back
          : action === "publish"
            ? resolve("changes")
            : resolve("changes?submitted=true"),
        {
          refreshAll: true,
          replace: true,
        },
      );
  } catch (e) {
    if (current === view) failure = getErrorMessage(e);
  } finally {
    pending = false;
  }
}
</script>

{#if view.show_submitted}
  <PagedList
    label="Submission pagination"
    back={view.back}
    count={view.contributions.length}
    limit={data.limit}
    next={view.next}
  >
    <Submitted
      contributions={view.contributions}
      csrf={data.account?.csrf}
    />
  </PagedList>
{:else}
  <div class="max-h-[30%] shrink-0 space-y-2 overflow-y-auto empty:hidden">
    {#if view.editing}
      <div class="page-gutter control-group flex-wrap py-2">
        <SectionHeading>Editing pull request #{view.editing.pull_number}</SectionHeading>
        <Button
          class="ml-auto"
          disabled={pending}
          onclick={() => save("discard")}
        >
          Discard revision
        </Button>
      </div>
    {/if}
    {#if published && !view.draft_count}
      <Notice tone="success">Published to {published}. The mappings index will update shortly.</Notice>
    {/if}
    {#if failure && !selected && !publishing}
      <Notice>{failure}</Notice>
    {/if}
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
          href={view.back}
        >
          Back to draft
        </Button>
      {:else}
        <Button
          class="ml-auto"
          href={previewLink}
          variant="primary"
        >
          Validate and inspect patch
        </Button>
      {/if}
    </div>
  {/if}
  {#if !view.preview}
    <PagedList
      label="Draft pagination"
      count={view.drafts.length}
      limit={data.limit}
      total={view.draft_count}
      back={view.back}
      pinned={!!selected}
    >
      {#each view.drafts as draft (draft.key)}
        {const pair = $derived("pair" in draft.content ? draft.content.pair : undefined)}
        {const name = $derived(
          pair ? pair.left.entry.title || pair.left.entry.reference : (draft.after ?? draft.before),
        )}
        <div
          data-page-row
          class={[
            "page-gutter relative flex h-14 items-center gap-4 border-b border-border-subtle/60 transition-colors",
            selected === draft ? "bg-accent/6 shadow-[inset_2px_0_var(--accent)]" : "hover:bg-white/3",
          ]}
        >
          <a
            href={draft.href}
            data-sveltekit-reset="false"
            aria-label={`Inspect ${name}`}
            aria-current={selected === draft ? "true" : undefined}
            class="absolute inset-0 z-1 outline-none focus-visible:ring-2 focus-visible:ring-accent focus-visible:ring-inset"
          ></a>
          <span class="w-20 shrink-0"><Chip>{draft.action}</Chip></span>
          {#if pair}
            <PairRow {...pair} />
          {:else}
            <code class="truncate text-meta">{name}</code>
          {/if}
        </div>
      {:else}
        <EmptyState
          class="h-full"
          title="No staged edits"
          icon={GitPullRequest}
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
      {/each}
    </PagedList>
  {:else}
    <div
      data-page-scroll
      class="page-gutter min-h-0 flex-1 space-y-(--section-gap) overflow-auto py-(--section-gap)"
    >
      <Patch
        patch={view.preview}
        href={previewLink}
      />
      <p class="wrap-anywhere text-label text-text-muted">
        GitHub will show you as the commit author using <code>{view.preview.author_email}</code>.
        {view.editing
          ? "Trakkin will add a commit to your existing pull request."
          : direct
            ? "You can publish directly to " + view.preview.base_branch + " or open a pull request."
            : "Trakkin will open a pull request for this draft."}
      </p>
    </div>
    <footer class="decision-bar page-gutter shrink-0">
      {#if view.preview.agreement}
        <label class="control-group flex-wrap">
          <Checkbox
            bind:checked={accepted}
            aria-label={`I agree to the ${view.preview.agreement.title}`}
          />
          I agree to the
        </label>
        <a
          class="text-accent"
          href={view.preview.agreement.url}
          target="_blank"
          rel="noopener noreferrer"
        >
          {view.preview.agreement.title}
        </a>
      {/if}
      <div class="control-group ml-auto flex-wrap">
        {#if direct}
          <Button
            disabled={pending || (!!view.preview.agreement && !accepted)}
            onclick={() => {
              failure = "";
              publishing = true;
            }}
          >
            Publish directly
          </Button>
        {/if}
        <Button
          variant="primary"
          loading={pending && !publishing}
          disabled={!!view.preview.agreement && !accepted}
          onclick={() => save("submit")}
        >
          {view.editing ? "Update pull request" : "Open pull request"}
        </Button>
      </div>
    </footer>
    {#if direct}
      <AlertDialog.Root bind:open={publishing}>
        <AlertDialog.Confirm
          title="Publish directly?"
          confirmLabel="Publish to {view.preview.base_branch}"
          variant="primary"
          busy={pending}
          error={failure}
          onconfirm={() => save("publish")}
        >
          Apply all {view.draft_count} staged {view.draft_count === 1 ? "change" : "changes"} to
          <strong>{view.preview.repository}</strong> on <strong>{view.preview.base_branch}</strong> without a pull request.
        </AlertDialog.Confirm>
      </AlertDialog.Root>
    {/if}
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
          {const { left, right, operator } = $derived(selected.content.pair)}
          <PairHeader
            left={[left]}
            right={[right]}
            {operator}
            label={selected.action}
          />
        {:else}
          <Chip>{selected.action}</Chip>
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
              {...composeLink(edit)}
            >
              Edit mapping
            </Button>
          {/if}
          <Button
            variant="danger"
            loading={pending}
            onclick={() => save("unstage")}
          >
            Unstage
          </Button>
        {/snippet}
      </Inspector>
    {/key}
  {/if}
{/if}
