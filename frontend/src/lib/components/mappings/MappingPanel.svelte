<script lang="ts">
import FileCode from "@lucide/svelte/icons/file-code";
import Pencil from "@lucide/svelte/icons/pencil";
import { Button, Chip, CopyButton, SectionHeading } from "@trakkin/svelte";
import type { Comparison, Entry, Fact, Mapping } from "#/lib/api/generated/client.ts";
import { sourceOf, type Line } from "#/lib/components/catalog/outline.ts";
import Facts from "#/lib/components/mappings/Facts.svelte";
import PairHeader from "#/lib/components/mappings/PairHeader.svelte";
import { formatDate } from "#/lib/format.ts";
import { composeLink, mayCompose } from "#/lib/state/compose.ts";
import { sourceName } from "#/lib/state/sources.ts";

type Props = { entry: Entry; line: Line; to: Entry; mappings: Mapping[] };

let { entry, line, to, mappings }: Props = $props();

const only = $derived(mappings.length === 1 ? mappings[0].comparison : undefined);
const operator = $derived(only?.operator ?? "<=>");
const reversed = $derived(!!only && only.operator !== "<=>" && only.left[0]?.entry.reference !== entry.reference);
const sides = $derived.by(() => {
  const shown = [
    { entry, detail: line.here },
    { entry: to, detail: line.there },
  ];
  return reversed ? shown.toReversed() : shown;
});
const facts = $derived(only?.positions.length ? compare(only) : []);

function compare({ left, positions }: Comparison): Fact[] {
  const [here, there] = (["left", "right"] as const).map((side) => {
    const reached = positions.flatMap((row) => row[side] ?? []);
    const days = reached.flatMap(({ date }) => date ?? []).toSorted();
    return [String(reached.length), ...[days[0], days.at(-1)].map((day) => (day ? formatDate(day) : null))];
  });
  const [first, second] = left[0]?.entry.reference === sides[0].entry.reference ? [here, there] : [there, here];
  return ["Items", "First date", "Last date"]
    .map((label, i) => ({ label, left: first[i], right: second[i] }))
    .filter(({ left, right }) => left ?? right);
}
</script>

<PairHeader
  left={[sides[0]]}
  right={[sides[1]]}
  {operator}
/>
{#if line.via}
  <p class="text-label text-text-secondary">These entries are connected through {sourceName(sourceOf(line.via))}.</p>
{/if}
{#if facts.length}
  <Facts
    left={sides[0].entry}
    right={sides[1].entry}
    {facts}
  />
{/if}
{#if only}
  <section class="space-y-2">
    <div class="control-group">
      <SectionHeading
        class="grow"
        level={3}
        icon={FileCode}
      >
        Mapping record
      </SectionHeading>
      <CopyButton
        value={only.record}
        label="Copy record"
      />
    </div>
    <pre class="code-block text-label">{only.record}</pre>
  </section>
{:else if mappings.length}
  <section class="space-y-2">
    <SectionHeading
      level={3}
      icon={FileCode}
    >
      Mapping records <Chip size="xs">{line.mappings.length}</Chip>
    </SectionHeading>
    {#each mappings as { id, comparison } (id)}
      <div class="flex items-start gap-2">
        <pre class="code-block min-w-0 flex-1 text-meta">{comparison.record}</pre>
        {#if mayCompose()}
          <Button
            size="sm"
            icon={Pencil}
            {...composeLink({ edit: id })}
          >
            Edit
          </Button>
        {/if}
      </div>
    {/each}
  </section>
{/if}
