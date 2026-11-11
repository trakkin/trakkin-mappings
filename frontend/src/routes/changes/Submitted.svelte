<script lang="ts">
import { getErrorMessage } from "$/lib/api/client";
import { manageContribution, type Contribution, type ContributionAction } from "$/lib/api/generated/client";
import { invalidateAll } from "$app/navigation";
import { GitPullRequest } from "@lucide/svelte";
import { Button, Chip, EmptyState, Notice } from "@trakkin/svelte";

type Props = {
  contributions: Contribution[];
  csrf?: string;
};

let { contributions, csrf }: Props = $props();

let pending = $state(false);
let failure = $state("");

async function manage({ id }: Contribution, action: ContributionAction) {
  if (!csrf || pending) return;
  pending = true;
  failure = "";
  try {
    await manageContribution({ csrf, id, action });
    await invalidateAll();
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
  <section
    data-page-row
    class="page-gutter flex flex-wrap items-center gap-3 border-b border-border-subtle py-3"
  >
    <div class="min-w-0 grow space-y-1">
      <div class="control-group flex-wrap">
        {#if entry.pull_number}
          <a
            href={`https://github.com/${entry.repository}/pull/${entry.pull_number}`}
            target="_blank"
            rel="noopener noreferrer"
            class="font-medium text-accent hover:underline"
          >
            Pull request #{entry.pull_number}
          </a>
        {:else}
          <span>Contribution #{entry.id}</span>
        {/if}
        <Chip>{entry.status.replaceAll("_", " ")}</Chip>
      </div>
      <p class="text-label text-text-muted">
        {entry.edits}
        {entry.edits === 1 ? "edit" : "edits"}
        {#if entry.status === "changed"}
          &middot; The branch changed outside Trakkin. Review the latest changes on GitHub.
        {:else if entry.status === "opening"}
          &middot; Waiting for GitHub to confirm your submission.
        {/if}
      </p>
    </div>
    {#if entry.pull_number}
      <Button
        size="sm"
        disabled={pending}
        onclick={() => manage(entry, "refresh")}>Refresh</Button
      >
    {:else}
      <Button
        variant="primary"
        size="sm"
        disabled={pending}
        onclick={() => manage(entry, "retry")}>Retry</Button
      >
    {/if}
  </section>
{:else}
  <EmptyState
    title="No submissions yet"
    icon={GitPullRequest}
    description="Submit a draft to track its review here."
  />
{/each}
