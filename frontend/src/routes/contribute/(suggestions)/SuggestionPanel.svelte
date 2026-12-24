<script lang="ts">
import Check from "@lucide/svelte/icons/check";
import ListChecks from "@lucide/svelte/icons/list-checks";
import Pencil from "@lucide/svelte/icons/pencil";
import TableProperties from "@lucide/svelte/icons/table-properties";
import Unlink from "@lucide/svelte/icons/unlink";
import { Checkbox, Chip, IconButton, Notice, Panel, SectionHeading } from "@trakkin/svelte";
import type { ComparedEntry, SuggestedPair, Suggestion } from "#/lib/api/generated/client.ts";
import { written } from "#/lib/components/catalog/outline.ts";
import Facts from "#/lib/components/mappings/Facts.svelte";
import PairHeader from "#/lib/components/mappings/PairHeader.svelte";
import Positions from "#/lib/components/mappings/Positions.svelte";
import { composeLink } from "#/lib/state/compose.ts";

type Props = { pair: SuggestedPair; suggestion: Suggestion; accepted: string[] };

let { pair, suggestion, accepted = $bindable() }: Props = $props();

const { mappings, facts, evidence } = $derived(suggestion);
const several = $derived(mappings.length > 1);

function places(sides: ComparedEntry[]) {
  return sides.map(({ places }) => written(places)).join(", ");
}

function toggle(proposal: string, on: boolean) {
  accepted = on ? [...accepted, proposal] : accepted.filter((other) => other !== proposal);
}
</script>

{#if !pair.current}
  <Notice tone="warning">This suggestion is out of date. You can dismiss it or wait for the next refresh.</Notice>
{/if}
<PairHeader
  left={[{ entry: pair.left }]}
  right={[{ entry: pair.right }]}
  operator={pair.operator}
/>
{#if evidence.length}
  <section class="space-y-2">
    <SectionHeading
      level={3}
      icon={ListChecks}
    >
      Why it was suggested
    </SectionHeading>
    <Panel class="divide-y divide-border-subtle overflow-hidden text-label">
      {#each evidence as reason}
        <p class="flex items-center gap-2.5 px-3 py-2 wrap-anywhere">
          <Check
            size={15}
            class="shrink-0 text-text-muted"
            aria-hidden="true"
          />{reason}
        </p>
      {/each}
    </Panel>
  </section>
{/if}
{#if several || mappings[0]?.comparison.positions.length}
  <section class="space-y-2">
    <SectionHeading
      level={3}
      icon={TableProperties}
    >
      {several ? "Suggested mappings" : "Suggested mapping"}
      {#if several}<Chip size="xs">{mappings.length}</Chip>{/if}
    </SectionHeading>
    {#each mappings as { proposal, comparison, edit, deny, current } (proposal)}
      {const here = $derived(places(comparison.left))}
      <Panel class="overflow-hidden text-label">
        <div class="flex items-center gap-2.5 bg-white/2 px-3 py-2">
          {#if several}
            <Checkbox
              aria-label={`Accept ${here}`}
              checked={accepted.includes(proposal)}
              disabled={!current}
              onCheckedChange={(on) => toggle(proposal, on === true)}
            />
          {/if}
          <p class="min-w-0 flex-1 wrap-anywhere">
            <span class="font-medium">{here}</span>
            <span class="px-1 text-text-muted">{comparison.operator}</span>
            <span class="text-accent">{places(comparison.right)}</span>
          </p>
          {#if several}
            <IconButton
              icon={Pencil}
              size="sm"
              variant="ghost"
              label="Edit mapping"
              {...composeLink(edit)}
            />
            <IconButton
              icon={Unlink}
              size="sm"
              variant="ghost"
              label="Create negative assertion"
              {...composeLink(deny)}
            />
          {/if}
        </div>
        <Positions positions={comparison.positions} />
      </Panel>
    {/each}
  </section>
{/if}
{#if facts.length}
  <Facts
    left={pair.left}
    right={pair.right}
    {facts}
  />
{/if}
