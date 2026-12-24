<script lang="ts">
import Activity from "@lucide/svelte/icons/activity";
import { AlertDialog, Notice, SectionHeading, Select } from "@trakkin/svelte";
import { onMount } from "svelte";
import { getErrorMessage } from "#/lib/api/client.ts";
import { getJobs, manageJob, type Job, type JobAction, type Jobs } from "#/lib/api/generated/client.ts";
import ActiveJob from "#/routes/admin/ActiveJob.svelte";
import JobCard from "#/routes/admin/JobCard.svelte";
import RecentJobs from "#/routes/admin/RecentJobs.svelte";

type Props = { csrf: string };

let { csrf }: Props = $props();

let jobs = $state<Jobs>();
let source = $state("*");
let jobType = $state<Job>();
let pageIndex = $state(0);
let paging = $state(false);
let pending = $state(false);
let failure = $state("");
let unavailable = $state("");
let publishing = $state(false);
let timer: ReturnType<typeof setTimeout>;
let request: AbortController | undefined;

const active = $derived(jobs?.overview.active ?? []);
let history = $derived(jobs?.overview);

onMount(() => {
  void refresh();
  return () => {
    clearTimeout(timer);
    request?.abort();
  };
});

function filterHistory(job?: Job) {
  jobType = job;
  pageIndex = 0;
  history = undefined;
  void refresh();
}

async function refresh(page = pageIndex) {
  clearTimeout(timer);
  request?.abort();
  const controller = new AbortController();
  request = controller;
  paging = !history || page !== pageIndex;
  try {
    const response = await getJobs({ page, job: jobType }, { signal: controller.signal });
    if (controller.signal.aborted) return;
    jobs = response;
    pageIndex = page;
    unavailable = "";
  } catch (error) {
    if (!controller.signal.aborted) unavailable = getErrorMessage(error);
  } finally {
    if (!controller.signal.aborted) {
      paging = false;
      timer = setTimeout(refresh, active.length ? 2000 : 15000);
    }
  }
}

async function submit(action: JobAction) {
  if (pending) return;
  pending = true;
  failure = "";
  try {
    await manageJob(action);
    publishing = false;
  } catch (error) {
    failure = getErrorMessage(error);
  } finally {
    pending = false;
    if (!request?.signal.aborted) await refresh();
  }
}

function run(job: Job, source?: string | null) {
  if (job === "discovery" && jobs?.auto_publish) {
    failure = "";
    publishing = true;
  } else void submit({ action: "run", csrf, job, source });
}

function selected(job: Job) {
  return source !== "*" && (job === "sync" || job === "index") ? source : null;
}

function blocked(job: Job) {
  if (job === "corpus" && !jobs?.corpus) return "Configure a repository to index this corpus.";
  if (job === "discovery" && !jobs?.discovery) return "Requires an indexed corpus and trusted rules.";
  if (job !== "corpus" && !jobs?.sources.length) return "No sources are installed.";
}

function disabled(job: Job, target?: string | null) {
  return (
    pending ||
    !!blocked(job) ||
    active.some((run) => run.job === job && (!target || !run.source || target === run.source))
  );
}
</script>

<section class="page-gutter @container space-y-3 pt-(--section-gap)">
  <div class="flex flex-wrap items-center gap-3">
    <SectionHeading
      class="grow"
      icon={Activity}
    >
      Maintenance
    </SectionHeading>
    {#if jobs?.sources.length}
      <Select
        ariaLabel="Source for sync and indexing"
        controlSize="sm"
        class="w-36 max-w-full @md:w-48"
        bind:value={source}
        items={[{ label: "All sources", value: "*" }, ...jobs.sources.map((name) => ({ label: name, value: name }))]}
      />
    {/if}
  </div>
  {#if failure || unavailable}
    <Notice>{failure || unavailable}</Notice>
  {/if}
  {#if jobs}
    {#each active as run (run.id)}
      <ActiveJob
        {run}
        {pending}
        oncancel={() => submit({ action: "cancel", id: run.id, csrf })}
      />
    {/each}
    {#if active.length}
      <p class="text-meta text-text-muted">Jobs continue after you leave.</p>
    {/if}
    <div class="grid gap-2 @min-[19rem]:grid-cols-2 @md:gap-3 @4xl:grid-cols-4">
      {#each jobs.overview.timings as timing (timing.job)}
        {const { job } = $derived(timing)}
        {const target = $derived(selected(job))}
        <JobCard
          {timing}
          source={target}
          blocked={blocked(job)}
          publishes={job === "discovery" && jobs.auto_publish}
          disabled={disabled(job, target)}
          onrun={() => run(job, target)}
        />
      {/each}
    </div>
  {:else if !unavailable}
    <p class="text-label text-text-muted">Loading jobs&hellip;</p>
  {/if}
</section>

<RecentJobs
  runs={history?.recent}
  {jobType}
  {pageIndex}
  hasNext={history?.has_more ?? false}
  loading={paging}
  unavailable={!!unavailable}
  disabled={({ job, source }) => disabled(job, source)}
  onfilter={filterHistory}
  onpage={refresh}
  onretry={({ job, source }) => run(job, source)}
/>

<AlertDialog.Root bind:open={publishing}>
  <AlertDialog.Confirm
    title="Run proposals with auto-publish?"
    confirmLabel="Run and publish"
    variant="primary"
    busy={pending}
    error={failure}
    onconfirm={() => submit({ action: "run", csrf, job: "discovery", source: null })}
  >
    This runs discovery across the catalog and publishes eligible changes directly to the configured branch without a
    pull request. Suggestions that need manual review stay in Contribute.
  </AlertDialog.Confirm>
</AlertDialog.Root>
