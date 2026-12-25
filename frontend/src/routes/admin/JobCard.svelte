<script lang="ts">
import Play from "@lucide/svelte/icons/play";
import { Button, Chip, Panel } from "@trakkin/svelte";
import { formatTimestamp } from "@trakkin/svelte/format";
import type { Timing } from "#/lib/api/generated/client.ts";
import { jobTypes } from "#/routes/admin/jobs.ts";

type Props = {
  timing: Timing;
  source: string | null;
  blocked?: string;
  publishes: boolean;
  disabled: boolean;
  onrun: () => void;
};

let { timing, source, blocked, publishes, disabled, onrun }: Props = $props();

const { label, description, icon: Icon } = $derived(jobTypes[timing.job]);
</script>

<Panel class="flex min-w-0 flex-col gap-2 p-3 @md:gap-3 @md:p-4">
  <div class="flex items-center justify-between gap-2">
    <span class="grid size-8 shrink-0 place-items-center rounded-panel bg-accent/8 text-accent @md:size-9">
      <Icon
        size={18}
        aria-hidden="true"
      />
    </span>
    <span class="text-right text-meta wrap-anywhere text-text-muted">{timing.expression ?? "On demand"}</span>
  </div>
  <div class="grow space-y-1">
    <h3 class="text-label font-semibold @md:text-body">{label}</h3>
    {#if publishes}
      <Chip
        size="xs"
        tone="success"
      >
        Auto-publish on
      </Chip>
    {/if}
    <p class="hidden text-label text-text-secondary @md:block">
      {publishes ? "Publish eligible matches to GitHub and send the rest to Suggestions." : description}
    </p>
  </div>
  <div class="space-y-0.5 text-meta wrap-anywhere text-text-muted">
    {#if blocked}
      {blocked}
    {:else}
      {#if source}<p class="text-text-secondary">{source}</p>{/if}
      <p>{timing.last_success ? `Last success ${formatTimestamp(timing.last_success)}` : "No successful runs"}</p>
      {#if timing.next_run}<p>Next run {formatTimestamp(timing.next_run)}</p>{/if}
    {/if}
  </div>
  <Button
    size="sm"
    icon={Play}
    aria-label={`Run now \u00b7 ${label}`}
    {disabled}
    onclick={onrun}
  >
    Run now
  </Button>
</Panel>
