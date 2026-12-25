<script lang="ts">
import { page } from "$app/state";
import ChevronRight from "@lucide/svelte/icons/chevron-right";
import GitPullRequest from "@lucide/svelte/icons/git-pull-request";
import { Chip, EmptyState } from "@trakkin/svelte";
import { countLabel, formatTimestamp } from "@trakkin/svelte/format";
import type { Submission } from "#/lib/api/generated/client.ts";
import ListHeader from "#/lib/components/layout/ListHeader.svelte";
import ListRow from "#/lib/components/layout/ListRow.svelte";
import PagedList from "#/lib/components/layout/PagedList.svelte";
import { withParams } from "#/lib/state/location.ts";
import { submissionStatus, submissionTitle, type OpenedSubmission } from "#/routes/changes/submission.ts";
import SubmissionInspector from "#/routes/changes/SubmissionInspector.svelte";

type Props = {
  submissions: Submission[];
  limit: number;
  next: string | null;
  opened?: OpenedSubmission;
  review?: boolean;
};

const columns =
  "page-gutter grid grid-cols-[minmax(0,1fr)_auto_1rem] @xl:grid-cols-[minmax(0,1fr)_minmax(0,1fr)_11rem_10rem_1rem]";

let { submissions, limit, next, opened, review = false }: Props = $props();

const back = $derived(withParams(page.url, { selected: null }));
const rows = $derived(
  submissions.map((submission) => ({
    submission,
    href: withParams(page.url, { selected: String(submission.id) }),
  })),
);
const index = $derived(rows.findIndex(({ submission }) => submission.id === opened?.submission.id));
</script>

<PagedList
  label="Submission pagination"
  count={rows.length}
  {limit}
  {back}
  {next}
  pinned={!!opened}
>
  {#if rows.length}
    <div
      role="table"
      aria-label="Submissions"
      class="@container text-label"
    >
      <ListHeader class={columns}>
        <span role="columnheader">Submission</span>
        <span
          role="columnheader"
          class="@max-xl:hidden"
        >
          {review ? "Author" : "Repository"}
        </span>
        <span
          role="columnheader"
          class="@max-xl:hidden"
        >
          Submitted
        </span>
        <span role="columnheader">Status</span>
        <span></span>
      </ListHeader>
      {#each rows as { submission, href } (submission.id)}
        {const title = $derived(submissionTitle(submission))}
        {const { label, tone } = $derived(submissionStatus(submission))}
        <ListRow
          {href}
          label={title}
          selected={submission.id === opened?.submission.id}
          class={[columns, "h-14"]}
        >
          <span
            role="cell"
            class="min-w-0"
          >
            <span class="block truncate font-medium">{title}</span>
            <span class="mt-0.5 block truncate text-meta text-text-muted">
              {countLabel(submission.changes, "change")}
            </span>
          </span>
          <span
            role="cell"
            class="truncate text-text-secondary @max-xl:hidden"
          >
            {review ? submission.login : submission.repository}
          </span>
          <span
            role="cell"
            class="text-text-secondary tabular-nums @max-xl:hidden"
          >
            {formatTimestamp(submission.submitted_at)}
          </span>
          <span
            role="cell"
            class="flex"
          >
            <Chip {tone}>{label}</Chip>
          </span>
          <ChevronRight
            size={16}
            class="text-text-muted"
            aria-hidden="true"
          />
        </ListRow>
      {/each}
    </div>
  {:else}
    <EmptyState
      class="h-full"
      icon={GitPullRequest}
      title={review ? "Nothing to review" : "No submissions yet"}
      description={review
        ? "Pull requests that others submit from this site show up here."
        : "Pull requests that you submit from your draft show up here."}
    />
  {/if}
</PagedList>

{#if opened}
  {#key opened.submission.id}
    <SubmissionInspector
      {...opened}
      {back}
      {rows}
      {index}
      {review}
    />
  {/key}
{/if}
