<script lang="ts">
import Scale from "@lucide/svelte/icons/scale";
import { SectionHeading, Table } from "@trakkin/svelte";
import type { Entry, Fact } from "#/lib/api/generated/client.ts";
import { sourceOf } from "#/lib/components/catalog/outline.ts";
import { sourceName } from "#/lib/state/sources.ts";

type Props = { left: Entry; right: Entry; facts: Fact[] };

let { left, right, facts }: Props = $props();
</script>

<section class="space-y-2">
  <SectionHeading
    level={3}
    icon={Scale}
  >
    Comparison
  </SectionHeading>
  <Table
    label="Comparison"
    class="table-fixed"
  >
    {#snippet headings()}
      <th class="w-28">Field</th>
      <th>{sourceName(sourceOf(left.reference))}</th>
      <th>{sourceName(sourceOf(right.reference))}</th>
    {/snippet}
    {#each facts as { label, left, right }}
      {const different = $derived(!!left && !!right && left.toLowerCase() !== right.toLowerCase())}
      <tr>
        <th
          scope="row"
          class="text-meta font-medium text-text-muted"
        >
          {label}
        </th>
        <td class="truncate">{left ?? "\u2014"}</td>
        <td class={["truncate", different && "font-medium text-warning"]}>
          {right ?? "\u2014"}{#if different}<span class="sr-only"> (differs)</span>{/if}
        </td>
      </tr>
    {/each}
  </Table>
</section>
