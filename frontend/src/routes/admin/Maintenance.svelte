<script lang="ts">
import { resolve } from "$app/paths";
import type { LucideIcon } from "@lucide/svelte";
import Activity from "@lucide/svelte/icons/activity";
import Database from "@lucide/svelte/icons/database";
import GitPullRequest from "@lucide/svelte/icons/git-pull-request";
import History from "@lucide/svelte/icons/history";
import Play from "@lucide/svelte/icons/play";
import RefreshCw from "@lucide/svelte/icons/refresh-cw";
import Sparkles from "@lucide/svelte/icons/sparkles";
import {
  AlertDialog,
  Button,
  Chip,
  Notice,
  Pagination,
  Panel,
  SectionHeading,
  Select,
  Spinner,
  Table,
} from "@trakkin/svelte";
import { onMount } from "svelte";
import { getErrorMessage } from "#/lib/api/client.ts";
import { getJobs, manageJob, Job, type JobAction, type Jobs, type Run } from "#/lib/api/generated/client.ts";

type Props = { csrf: string };

const tasks = {
  sync: {
    label: "Sync and index sources",
    description: "Fetch catalog changes and make them searchable.",
    icon: RefreshCw,
  },
  index: {
    label: "Index saved records",
    description: "Refresh the search index from local records.",
    icon: Database,
  },
  corpus: {
    label: "Update corpus",
    description: "Index the latest reviewed mappings from the repository.",
    icon: GitPullRequest,
  },
  discovery: {
    label: "Propose mappings",
    description: "Save suggestions in Contribute for review before publication.",
    icon: Sparkles,
  },
} satisfies Record<Job, { label: string; description: string; icon: LucideIcon }>;

const jobTypes = Object.values(Job).map((value) => ({ value, label: tasks[value].label }));

let { csrf }: Props = $props();

let jobs = $state<Jobs>();
let source = $state("*");
let jobType = $state<Job>();
let pageIndex = $state(0);
let paging = $state(false);
let pending = $state(false);
let failure = $state("");
let unavailable = $state("");
let confirmation = $state<number>();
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

function filterHistory(value: string) {
  jobType = jobTypes.find((item) => item.value === value)?.value;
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
  confirmation = undefined;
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

function runTask(job: Job, source?: string | null) {
  if (job === "discovery" && jobs?.auto_publish) {
    failure = "";
    publishing = true;
  } else void submit({ action: "run", csrf, job, source });
}

function selected(job: Job) {
  return source !== "*" && (job === "sync" || job === "index") ? source : null;
}

function disabled(job: Job, target?: string | null) {
  if (!jobs || pending) return true;
  if (job === "corpus" && !jobs.corpus) return true;
  if (job === "discovery" && !jobs.discovery) return true;
  if (job !== "corpus" && !jobs.sources.length) return true;
  return active.some((run) => run.job === job && (!target || !run.source || target === run.source));
}

function title(run: Run) {
  return run.source ? `${tasks[run.job].label} \u00b7 ${run.source}` : tasks[run.job].label;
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
      {const running = $derived(run.status === "running" || run.status === "finalizing")}
      <Panel
        element="section"
        aria-label={`Active job #${run.id}`}
        tone={running ? "accent" : "warning"}
        class="space-y-3 p-4"
      >
        <div class="flex flex-wrap items-center gap-3">
          <Chip tone={running ? "accent" : "warning"}>
            {#if running}<Spinner size={13} />{/if}
            {run.status}
          </Chip>
          <div class="min-w-0 grow @max-md:order-last @max-md:basis-full">
            <h3 class="font-semibold wrap-anywhere">{title(run)}</h3>
            <p class="text-meta text-text-muted tabular-nums">
              #{run.id} &middot; {run.origin} &middot; {run.started_at ?? run.queued_at}
            </p>
          </div>
          {#if run.status === "queued" || (run.status === "running" && (run.job === "sync" || run.job === "discovery"))}
            {#if confirmation === run.id}
              <div class="control-group ml-auto flex-wrap">
                <Button
                  size="sm"
                  onclick={() => (confirmation = undefined)}
                >
                  Keep job
                </Button>
                <Button
                  size="sm"
                  variant="danger"
                  disabled={pending}
                  onclick={() => submit({ action: "cancel", id: run.id, csrf })}
                >
                  Confirm cancellation
                </Button>
              </div>
            {:else}
              <Button
                class="ml-auto"
                size="sm"
                onclick={() => (confirmation = run.id)}
              >
                Cancel
              </Button>
            {/if}
          {/if}
        </div>
        {#if run.progress}
          <p
            class="rounded-control bg-surface-canvas/50 px-3 py-2 text-label wrap-anywhere whitespace-pre-line text-text-secondary tabular-nums"
          >
            {run.progress}
          </p>
        {/if}
      </Panel>
    {/each}
    <div class="grid gap-2 @min-[19rem]:grid-cols-2 @md:gap-3 @4xl:grid-cols-4">
      {#each jobs.overview.timings as timing (timing.job)}
        {const job = $derived(timing.job)}
        {const task = $derived(tasks[job])}
        {const target = $derived(selected(job))}
        <Panel class="flex min-w-0 flex-col gap-2 p-3 @md:gap-3 @md:p-4">
          <div class="flex items-center justify-between gap-2">
            <span class="grid size-8 shrink-0 place-items-center rounded-panel bg-accent/8 text-accent @md:size-9">
              <task.icon
                size={18}
                aria-hidden="true"
              />
            </span>
            <span class="text-right text-meta wrap-anywhere text-text-muted">{timing.expression ?? "On demand"}</span>
          </div>
          <div class="grow space-y-1">
            <h3 class="text-label font-semibold @md:text-body">{task.label}</h3>
            {#if job === "discovery" && jobs.auto_publish}
              <Chip
                size="xs"
                tone="success"
              >
                Auto-publish on
              </Chip>
              <p class="hidden text-label text-text-secondary @md:block">
                Publish eligible matches to GitHub and send the rest to Suggestions.
              </p>
            {:else}
              <p class="hidden text-label text-text-secondary @md:block">{task.description}</p>
            {/if}
          </div>
          <div class="space-y-0.5 text-meta wrap-anywhere text-text-muted tabular-nums">
            {#if job === "corpus" && !jobs.corpus}
              Configure a repository to index this corpus.
            {:else if job === "discovery" && !jobs.discovery}
              Requires an indexed corpus and trusted rules.
            {:else}
              {#if target}<p class="text-text-secondary">{target}</p>{/if}
              <p>{timing.last_success ? `Last success ${timing.last_success}` : "No successful runs"}</p>
              {#if timing.next_run}<p>Next run {timing.next_run}</p>{/if}
            {/if}
          </div>
          <Button
            size="sm"
            icon={Play}
            aria-label={`Run now \u00b7 ${task.label}`}
            disabled={disabled(job, target)}
            onclick={() => runTask(job, target)}
          >
            Run now
          </Button>
        </Panel>
      {/each}
    </div>
    <p class="text-meta text-text-muted">Jobs continue after you leave. Times are UTC.</p>
  {:else if !unavailable}
    <p class="text-label text-text-muted">Loading jobs&hellip;</p>
  {/if}
</section>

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
      items={[{ label: "All job types", value: "*" }, ...jobTypes]}
      onValueChange={filterHistory}
    />
    <Pagination
      label="Recent jobs"
      {pageIndex}
      hasNext={history?.has_more ?? false}
      loading={paging}
      onprevious={() => refresh(pageIndex - 1)}
      onnext={() => refresh(pageIndex + 1)}
    />
  </div>
  <Table
    label="Recent jobs"
    viewportClass="@container"
  >
    {#snippet headings()}
      <th>Job</th>
      <th>Status</th>
      <th class="@max-2xl:hidden">Finished</th>
      <th class="@max-2xl:hidden">Details</th>
      <th class="text-right">Actions</th>
    {/snippet}
    {#each history?.recent ?? [] as run (run.id)}
      <tr>
        <td class="min-w-32 wrap-anywhere whitespace-normal">
          <span class="font-medium">{title(run)}</span>
          <div class="text-meta text-text-muted">#{run.id} &middot; {run.origin}</div>
          <div class="text-meta text-text-muted @2xl:hidden">{run.finished_at}</div>
          {#if run.progress}<div class="text-meta text-text-secondary @2xl:hidden">{run.progress}</div>{/if}
        </td>
        <td>
          <Chip
            status
            tone={run.status === "succeeded" ? "success" : run.status === "failed" ? "danger" : "neutral"}
          >
            {run.status}
          </Chip>
        </td>
        <td class="text-meta text-text-muted tabular-nums @max-2xl:hidden">{run.finished_at}</td>
        <td class="max-w-sm text-meta wrap-anywhere whitespace-pre-line text-text-secondary @max-2xl:hidden">
          {run.progress ?? "\u2014"}
        </td>
        <td class="text-right">
          {#if run.job === "discovery" && run.status === "succeeded"}
            <Button
              size="sm"
              href={resolve("contribute")}
            >
              View queue
            </Button>
          {:else if run.origin !== "cli" && (run.status === "failed" || run.status === "cancelled")}
            <Button
              size="sm"
              disabled={disabled(run.job, run.source)}
              onclick={() => runTask(run.job, run.source)}
            >
              Retry
            </Button>
          {/if}
        </td>
      </tr>
    {:else}
      <tr>
        <td
          colspan="5"
          class="text-center text-text-muted"
        >
          {history
            ? jobType
              ? "No completed jobs of this type."
              : "No completed jobs yet."
            : unavailable
              ? "History unavailable"
              : "Loading history\u2026"}
        </td>
      </tr>
    {/each}
  </Table>
</section>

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
