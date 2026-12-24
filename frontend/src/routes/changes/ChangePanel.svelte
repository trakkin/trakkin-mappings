<script lang="ts">
import FileDiff from "@lucide/svelte/icons/file-diff";
import TableProperties from "@lucide/svelte/icons/table-properties";
import { Notice, Panel, SectionHeading } from "@trakkin/svelte";
import type { ChangeDetails } from "#/lib/api/generated/client.ts";
import ChangedRecords from "#/lib/components/mappings/ChangedRecords.svelte";
import { describe } from "#/lib/components/mappings/pair.ts";
import PairHeader from "#/lib/components/mappings/PairHeader.svelte";
import Positions from "#/lib/components/mappings/Positions.svelte";

type Props = { details: ChangeDetails };

let { details }: Props = $props();

const { change, comparison, before, after, findings } = $derived(details);
</script>

{#each findings as finding}
  <Notice tone="warning">{finding}</Notice>
{/each}
{#if comparison}
  <PairHeader
    {...describe(comparison)}
    operator={comparison.operator}
    relation={comparison.relation}
    {change}
  />
  {#if comparison.positions.length}
    <section class="space-y-2">
      <SectionHeading
        level={3}
        icon={TableProperties}
      >
        Positions
      </SectionHeading>
      <Panel class="overflow-hidden">
        <Positions positions={comparison.positions} />
      </Panel>
    </section>
  {/if}
{:else}
  <Notice tone="warning">This mapping no longer exists. Discard this change to submit the others.</Notice>
{/if}
<section class="space-y-2">
  <SectionHeading
    level={3}
    icon={FileDiff}
  >
    What changed
  </SectionHeading>
  <ChangedRecords
    removed={before ? [before] : []}
    added={after ? [after] : []}
  />
</section>
