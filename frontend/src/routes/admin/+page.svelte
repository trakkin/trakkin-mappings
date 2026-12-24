<script lang="ts">
import GitBranch from "@lucide/svelte/icons/git-branch";
import { Chip, PageFrame, SectionHeading } from "@trakkin/svelte";
import Accounts from "#/routes/admin/Accounts.svelte";
import Maintenance from "#/routes/admin/Maintenance.svelte";
import type { PageProps as Props } from "./$types";

let { data }: Props = $props();
</script>

<PageFrame title="Administration">
  {#if data.maintenance && data.account}<Maintenance csrf={data.account.csrf} />{/if}
  <Accounts
    accounts={data.accounts}
    hasNext={data.has_more}
    pageIndex={data.pageIndex}
    search={data.search}
  />
  <section class="page-gutter space-y-2 py-(--section-gap)">
    <SectionHeading icon={GitBranch}>Publication</SectionHeading>
    <div class="flex flex-wrap items-center gap-3">
      <Chip
        status
        tone={data.publishing ? "success" : "warning"}
      >
        {data.publishing ? "Enabled" : "Disabled"}
      </Chip>
      <a
        class="min-w-0 wrap-anywhere text-accent hover:underline"
        href={`https://github.com/${data.repository}`}
        rel="noopener noreferrer"
        target="_blank"
      >
        {data.repository}
      </a>
    </div>
    <p class="wrap-anywhere text-label text-text-muted">
      {#if data.publishing}
        Contributions open pull requests in this repository.
      {:else}
        {data.corpus ? `The index follows ${data.corpus}.` : "No corpus is indexed."} Index this repository to publish contributions.
      {/if}
    </p>
  </section>
</PageFrame>
