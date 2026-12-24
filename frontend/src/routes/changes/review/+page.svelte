<script lang="ts">
import { resolve } from "$app/paths";
import { page } from "$app/state";
import GitPullRequest from "@lucide/svelte/icons/git-pull-request";
import { Button, Chip, EmptyState, Notice, SectionHeading } from "@trakkin/svelte";
import { pullUrl, statusLabel } from "#/routes/changes/pull.ts";
import type { PageProps as Props } from "./$types";

let { data }: Props = $props();

const submission = $derived(data.submission);
</script>

{#if submission}
  <div class="page-gutter space-y-(--section-gap) pt-(--section-gap)">
    <div class="flex items-center justify-between gap-3">
      <SectionHeading class="grow">Pull request #{submission.pull_number} by @{submission.login}</SectionHeading>
      <Button href={resolve(`changes/review?after=${submission.id}`)}>Skip</Button>
    </div>
    <p class="wrap-anywhere text-meta text-text-muted">
      Base revision: <code class="text-meta">{submission.revision}</code>
    </p>
    {#each submission.edits as edit}
      <section class="space-y-2 border-t pt-3">
        {#if edit.original}
          <SectionHeading>Before</SectionHeading>
          <pre class="code-block text-label">{submission.originals[edit.original] ?? edit.original}</pre>
        {/if}
        <SectionHeading>{edit.text ? "Proposed record" : "Remove record"}</SectionHeading>
        {#if edit.text}
          <pre class="code-block text-label">{edit.text}</pre>
        {/if}
        {#each edit.findings ?? [] as finding}
          <Notice tone="warning">{finding}</Notice>
        {/each}
      </section>
    {/each}
    <footer class="decision-bar">
      <Chip>{statusLabel(submission.status)}</Chip>
      <Button
        variant="primary"
        class="ml-auto"
        href={pullUrl(submission.repository, submission.pull_number)}
        target="_blank"
        rel="noopener noreferrer"
      >
        Review on GitHub
      </Button>
    </footer>
  </div>
{:else}
  <EmptyState
    title="Nothing to review"
    icon={GitPullRequest}
  >
    {#snippet actions()}
      {#if page.url.searchParams.has("after")}
        <Button href={resolve("changes/review")}>Return to start</Button>
      {/if}
    {/snippet}
  </EmptyState>
{/if}
