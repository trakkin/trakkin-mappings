<script lang="ts">
import { AlertDialog, Button, Chip, Panel, Spinner } from "@trakkin/svelte";
import { formatTimestamp } from "@trakkin/svelte/format";
import type { Run } from "#/lib/api/generated/client.ts";
import { jobTitle, origins, statuses } from "#/routes/admin/jobs.ts";

type Props = { run: Run; pending: boolean; oncancel: () => Promise<void> };

let { run, pending, oncancel }: Props = $props();

const { label, tone } = $derived(statuses[run.status]);
const running = $derived(run.status === "running" || run.status === "finalizing");
const cancellable = $derived(
  run.status === "queued" || (run.status === "running" && (run.job === "sync" || run.job === "discovery")),
);
let confirming = $state(false);
</script>

<Panel
  element="section"
  aria-label={`Active job #${run.id}`}
  tone={running ? "accent" : "warning"}
  class="space-y-3 p-4"
>
  <div class="flex items-center gap-3">
    <Chip {tone}>
      {#if running}<Spinner size={13} />{/if}
      {label}
    </Chip>
    <div class="min-w-0 grow">
      <h3 class="font-semibold wrap-anywhere">{jobTitle(run)}</h3>
      <p class="text-meta text-text-muted">
        #{run.id} &middot; {origins[run.origin]} &middot; {formatTimestamp(run.started_at ?? run.queued_at)}
      </p>
    </div>
    {#if cancellable}
      <Button
        size="sm"
        onclick={() => (confirming = true)}
      >
        Cancel
      </Button>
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

<AlertDialog.Root bind:open={() => confirming && cancellable, (open) => (confirming = open)}>
  <AlertDialog.Confirm
    title="Cancel this job?"
    confirmLabel="Cancel job"
    busy={pending}
    onconfirm={() => oncancel().then(() => (confirming = false))}
  >
    {jobTitle(run)} stops as soon as it can. You can run it again later.
  </AlertDialog.Confirm>
</AlertDialog.Root>
