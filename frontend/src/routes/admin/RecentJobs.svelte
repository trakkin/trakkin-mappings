<script lang="ts">
import { resolve } from "$app/paths";
import History from "@lucide/svelte/icons/history";
import { Button, Chip, Dialog, MetadataGrid, Pagination, SectionHeading, Select, Table } from "@trakkin/svelte";
import { formatTimestamp } from "@trakkin/svelte/format";
import type { Job, Run } from "#/lib/api/generated/client.ts";
import { jobTitle, jobTypeItems, origins, statuses } from "#/routes/admin/jobs.ts";

type Props = {
  runs?: Run[];
  jobType?: Job;
  pageIndex: number;
  hasNext: boolean;
  loading: boolean;
  unavailable: boolean;
  disabled: (run: Run) => boolean;
  onfilter: (job?: Job) => void;
  onpage: (index: number) => void;
  onretry: (run: Run) => void;
};

let { runs, jobType, pageIndex, hasNext, loading, unavailable, disabled, onfilter, onpage, onretry }: Props = $props();

let opened = $state<Run>();
let open = $state(false);
</script>

<section class="page-gutter @container space-y-3 border-b border-border-subtle py-(--section-gap)">
  <div class="flex flex-wrap items-center gap-3">
    <SectionHeading
      class="grow"
      icon={History}
    >
      Recent jobs
    </SectionHeading>
    <Select
      ariaLabel="Filter by job type"
      controlSize="sm"
      class="w-56 @max-lg:order-last @max-lg:w-full"
      value={jobType ?? "*"}
      items={[{ label: "All job types", value: "*" }, ...jobTypeItems]}
      onValueChange={(value) => onfilter(jobTypeItems.find((type) => type.value === value)?.value)}
    />
    <Pagination
      label="Recent jobs"
      {pageIndex}
      {hasNext}
      {loading}
      onprevious={() => onpage(pageIndex - 1)}
      onnext={() => onpage(pageIndex + 1)}
    />
  </div>
  {#if runs?.length}
    <Table
      label="Recent jobs"
      class="table-fixed"
    >
      {#snippet headings()}
        <th>Job</th>
        <th class="w-32">Status</th>
        <th class="w-48 @max-2xl:hidden">Finished</th>
        <th class="@max-2xl:hidden">Result</th>
      {/snippet}
      {#each runs as run (run.id)}
        {const { label, tone } = $derived(statuses[run.status])}
        <tr class="relative">
          <td class="truncate">
            <button
              type="button"
              class="cursor-pointer font-medium outline-none after:absolute after:inset-0 focus-visible:text-accent"
              onclick={() => {
                opened = run;
                open = true;
              }}
            >
              {jobTitle(run)}
            </button>
          </td>
          <td>
            <Chip
              status
              {tone}
            >
              {label}
            </Chip>
          </td>
          <td class="text-text-muted @max-2xl:hidden">{run.finished_at && formatTimestamp(run.finished_at)}</td>
          <td class="truncate text-text-secondary @max-2xl:hidden">{run.progress ?? "\u2014"}</td>
        </tr>
      {/each}
    </Table>
  {:else}
    <p class="py-3 text-center text-label text-text-muted">
      {#if runs}
        {jobType ? "No completed jobs of this type." : "No completed jobs yet."}
      {:else}
        {unavailable ? "History unavailable" : "Loading history\u2026"}
      {/if}
    </p>
  {/if}
</section>

<Dialog.Root bind:open>
  {#if opened}
    {const { id, job, origin, status, progress, queued_at, started_at, finished_at } = $derived(opened)}
    {const retry = $derived(origin !== "cli" && (status === "failed" || status === "cancelled"))}
    <Dialog.Content size="lg">
      <Dialog.Header
        title={jobTitle(opened)}
        closeLabel="Close job"
        onclose={() => (open = false)}
      >
        {#snippet description()}
          #{id} &middot; {origins[origin]}
        {/snippet}
      </Dialog.Header>
      <Dialog.Body class="space-y-(--section-gap)">
        <MetadataGrid
          items={[
            ["Status", statuses[status].label],
            ["Queued", formatTimestamp(queued_at)],
            ["Started", started_at ? formatTimestamp(started_at) : "\u2014"],
            ["Finished", finished_at ? formatTimestamp(finished_at) : "\u2014"],
          ]}
        />
        {#if progress}<pre class="code-block text-label">{progress}</pre>{/if}
      </Dialog.Body>
      {#if retry || (job === "discovery" && status === "succeeded")}
        <Dialog.Footer>
          {#if retry}
            <Button
              disabled={disabled(opened)}
              onclick={() => {
                open = false;
                if (opened) onretry(opened);
              }}
            >
              Run again
            </Button>
          {:else}
            <Button href={resolve("contribute")}>Review suggestions</Button>
          {/if}
        </Dialog.Footer>
      {/if}
    </Dialog.Content>
  {/if}
</Dialog.Root>
