<script lang="ts">
import { goto, refreshAll } from "$app/navigation";
import { resolve } from "$app/paths";
import { page } from "$app/state";
import ChevronRight from "@lucide/svelte/icons/chevron-right";
import GitCompareArrows from "@lucide/svelte/icons/git-compare-arrows";
import Pencil from "@lucide/svelte/icons/pencil";
import { AlertDialog, Button, Chip, Notice, Panel, SectionHeading } from "@trakkin/svelte";
import { formatTimestamp } from "@trakkin/svelte/format";
import { getErrorMessage } from "#/lib/api/client.ts";
import {
  manageSubmission,
  type ChangeDetails,
  type Submission,
  type SubmissionAction,
} from "#/lib/api/generated/client.ts";
import Inspector from "#/lib/components/layout/Inspector.svelte";
import ChangeChip from "#/lib/components/mappings/ChangeChip.svelte";
import ChangedRecords from "#/lib/components/mappings/ChangedRecords.svelte";
import { describe } from "#/lib/components/mappings/pair.ts";
import PairRow from "#/lib/components/mappings/PairRow.svelte";
import Positions from "#/lib/components/mappings/Positions.svelte";
import { isActive, submissionStatus, submissionTitle } from "#/routes/changes/submission.ts";

type Props = {
  submission: Submission;
  changes: ChangeDetails[];
  back: string;
  rows: { href: string }[];
  index: number;
  review: boolean;
};

let { submission, changes, back, rows, index, review }: Props = $props();

const { id, version, status, delivered, pull_number, repository, login, submitted_at } = $derived(submission);
const title = $derived(submissionTitle(submission));
const shown = $derived(submissionStatus(submission));
const active = $derived(isActive(status));
let withdrawing = $state(false);
let pending = $state<SubmissionAction>();
let failure = $state("");

async function manage(action: SubmissionAction) {
  if (!page.data.account || pending) return;
  pending = action;
  failure = "";
  try {
    await manageSubmission({ csrf: page.data.account.csrf, id, version, action });
    withdrawing = false;
    if (action === "edit") await goto(resolve("changes"), { refreshAll: true });
    else await refreshAll();
  } catch (cause) {
    failure = getErrorMessage(cause);
  } finally {
    pending = undefined;
  }
}
</script>

{#snippet actions()}
  {#if failure && !withdrawing}<Notice>{failure}</Notice>{/if}
  {#if pull_number}
    <Button
      variant={review ? "primary" : "secondary"}
      class={review ? undefined : "mr-auto"}
      href="https://github.com/{repository}/pull/{pull_number}"
      target="_blank"
      rel="noopener noreferrer"
    >
      {review ? "Review on GitHub" : "Open on GitHub"}
    </Button>
  {/if}
  {#if !review}
    {#if pull_number}
      <Button
        loading={pending === "refresh"}
        disabled={!!pending}
        onclick={() => manage("refresh")}
      >
        Refresh
      </Button>
    {/if}
    {#if active && delivered}
      <Button
        variant="danger"
        disabled={!!pending}
        onclick={() => (withdrawing = true)}
      >
        Withdraw
      </Button>
      <Button
        variant="primary"
        icon={Pencil}
        loading={pending === "edit"}
        disabled={!!pending}
        onclick={() => manage("edit")}
      >
        Edit
      </Button>
    {:else if active}
      <Button
        variant="primary"
        loading={pending === "retry"}
        disabled={!!pending}
        onclick={() => manage("retry")}
      >
        Send again
      </Button>
    {/if}
  {/if}
{/snippet}

<Inspector
  {title}
  {back}
  {rows}
  {index}
  {actions}
>
  {#if status === "changed"}
    <Notice tone="warning">This pull request was changed on GitHub. Continue working on it there.</Notice>
  {:else if active && !delivered}
    <Notice tone="warning">GitHub hasn't confirmed your latest changes. Send them again.</Notice>
  {:else if !delivered}
    <Notice tone="warning">The pull request closed before your latest changes reached GitHub.</Notice>
  {/if}
  <div class="flex items-center gap-3">
    <Chip tone={shown.tone}>{shown.label}</Chip>
    <p class="min-w-0 text-label wrap-anywhere text-text-secondary">
      Submitted by {login} to {repository} on {formatTimestamp(submitted_at)}
    </p>
  </div>
  <section class="space-y-2">
    <SectionHeading
      level={3}
      icon={GitCompareArrows}
    >
      Changes <Chip size="xs">{changes.length}</Chip>
    </SectionHeading>
    {#each changes as { key, change, comparison, before, after, findings } (key)}
      <Panel class="overflow-hidden">
        <details
          open={changes.length === 1}
          class="group/change"
        >
          <summary
            class="flex min-h-14 cursor-pointer list-none items-center gap-3 px-3 py-2 hover:bg-white/3 [&::-webkit-details-marker]:hidden"
          >
            <ChevronRight
              size={14}
              class="shrink-0 text-text-muted transition-transform group-open/change:rotate-90"
              aria-hidden="true"
            />
            {#if comparison}
              <PairRow
                {...describe(comparison)}
                operator={comparison.operator}
              />
            {:else}
              <span class="min-w-0 flex-1 truncate text-label text-text-muted">This mapping no longer exists</span>
            {/if}
            <ChangeChip {change} />
          </summary>
          {#if comparison?.positions.length}<Positions positions={comparison.positions} />{/if}
          <div class="space-y-2 border-t border-border-subtle p-3">
            {#each findings as finding}
              <Notice tone="warning">{finding}</Notice>
            {/each}
            <ChangedRecords
              removed={before ? [before] : []}
              added={after ? [after] : []}
            />
          </div>
        </details>
      </Panel>
    {/each}
  </section>
</Inspector>

<AlertDialog.Root bind:open={withdrawing}>
  <AlertDialog.Confirm
    title="Withdraw {title.toLowerCase()}?"
    confirmLabel="Withdraw"
    busy={!!pending}
    error={failure}
    onconfirm={() => manage("withdraw")}
  >
    This closes the pull request on GitHub without merging it.
  </AlertDialog.Confirm>
</AlertDialog.Root>
