<script lang="ts">
import { goto, refreshAll } from "$app/navigation";
import { resolve } from "$app/paths";
import GitPullRequest from "@lucide/svelte/icons/git-pull-request";
import { Button, Chip, EmptyState, Notice } from "@trakkin/svelte";
import { getErrorMessage } from "#/lib/api/client.ts";
import { manageContribution, type Contribution, type ContributionAction } from "#/lib/api/generated/client.ts";
import { pullUrl, statusLabel } from "#/routes/changes/pull.ts";

type Props = {
  contributions: Contribution[];
  csrf?: string;
};

let { contributions, csrf }: Props = $props();

let pending = $state(false);
let failure = $state("");
let confirmWithdrawal = $state<number>();

async function manage({ id, version }: Contribution, action: Exclude<ContributionAction, "cancel">) {
  if (!csrf || pending) return;
  pending = true;
  failure = "";
  try {
    await manageContribution({ csrf, id, version, action });
    confirmWithdrawal = undefined;
    if (action === "edit") await goto(resolve("changes"), { refreshAll: true });
    else await refreshAll();
  } catch (e) {
    failure = getErrorMessage(e);
  } finally {
    pending = false;
  }
}
</script>

{#if failure}
  <Notice>{failure}</Notice>
{/if}
{#each contributions as entry (entry.id)}
  {const active = $derived(!["closed", "merged", "changed"].includes(entry.status))}
  <section
    data-page-row
    class="page-gutter flex flex-wrap items-center gap-3 border-b border-border-subtle py-3"
  >
    <div class="min-w-0 grow space-y-1">
      <div class="control-group flex-wrap">
        {#if entry.pull_number}
          <a
            href={pullUrl(entry.repository, entry.pull_number)}
            target="_blank"
            rel="noopener noreferrer"
            class="font-medium text-accent hover:underline"
          >
            Pull request #{entry.pull_number}
          </a>
        {:else}
          <span>Contribution #{entry.id}</span>
        {/if}
        <Chip>{statusLabel(entry.status)}</Chip>
      </div>
      <p class="text-label text-text-muted">
        {entry.edits}
        {entry.edits === 1 ? "edit" : "edits"}
        {#if entry.status === "changed"}
          &middot; The branch changed outside Trakkin. Review the latest changes on GitHub.
        {:else if !entry.delivered && active}
          &middot; Waiting for GitHub to confirm your submission.
        {:else if !entry.delivered}
          &middot; This revision didn't reach GitHub before the pull request closed.
        {/if}
      </p>
    </div>
    <div class="control-group flex-wrap">
      {#if confirmWithdrawal === entry.id}
        <span>Close this pull request?</span>
        <Button
          size="sm"
          disabled={pending}
          onclick={() => (confirmWithdrawal = undefined)}
        >
          Keep open
        </Button>
        <Button
          size="sm"
          variant="danger"
          disabled={pending}
          onclick={() => manage(entry, "withdraw")}
        >
          Confirm withdrawal
        </Button>
      {:else}
        {#if entry.pull_number}
          <Button
            size="sm"
            disabled={pending}
            onclick={() => manage(entry, "refresh")}
          >
            Refresh
          </Button>
        {/if}
        {#if !entry.delivered && active}
          <Button
            variant="primary"
            size="sm"
            disabled={pending}
            onclick={() => manage(entry, "retry")}
          >
            Retry
          </Button>
        {:else if active}
          <Button
            size="sm"
            disabled={pending}
            onclick={() => manage(entry, "edit")}
          >
            Edit submission
          </Button>
          <Button
            size="sm"
            variant="danger"
            disabled={pending}
            onclick={() => (confirmWithdrawal = entry.id)}
          >
            Withdraw
          </Button>
        {/if}
      {/if}
    </div>
  </section>
{:else}
  <EmptyState
    title="No submissions yet"
    icon={GitPullRequest}
    description="Submit a draft to track its review here."
  />
{/each}
