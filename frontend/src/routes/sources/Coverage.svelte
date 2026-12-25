<script lang="ts">
import { resolve } from "$app/paths";
import TableProperties from "@lucide/svelte/icons/table-properties";
import { SectionHeading, Table } from "@trakkin/svelte";
import type { SourceSummary, TypeSummary } from "#/lib/api/generated/client.ts";
import SourceTile from "#/lib/components/catalog/SourceTile.svelte";
import { filterBy } from "#/lib/components/search/filters.ts";
import { mayCompose } from "#/lib/state/compose.ts";
import { sourceName } from "#/lib/state/sources.ts";

type Props = { sources: SourceSummary[] };

let { sources }: Props = $props();

const rows = $derived(sources.flatMap(({ namespace, types }) => types.map((type) => ({ namespace, ...type }))));

function percent(count: number, total: number) {
  const share = (100 * count) / total;
  if (count && share < 1) return "<1%";
  return `${count < total ? Math.min(99, Math.round(share)) : 100}%`;
}

function missing(source: string, { label }: TypeSummary, unmapped: string) {
  const filter = filterBy("type", "eq", label);
  return resolve("contribute/not-mapped") + "?" + new URLSearchParams({ source, unmapped, filter });
}
</script>

<section class="space-y-3">
  <SectionHeading icon={TableProperties}>Coverage</SectionHeading>
  <Table label="Entries mapped to each source">
    {#snippet headings()}
      <th>Entries</th>
      <th class="text-right">Total</th>
      {#each sources as { namespace }}
        <th class="text-right">
          <span class="inline-flex items-center gap-1.5 align-middle whitespace-nowrap">
            <SourceTile
              source={namespace}
              size="sm"
              labelled
            />
            {sourceName(namespace)}
          </span>
        </th>
      {/each}
    {/snippet}
    {#each rows as row (row.namespace + row.label)}
      <tr>
        <th
          scope="row"
          class="font-medium"
        >
          <span class="flex items-center gap-2 whitespace-nowrap">
            <SourceTile
              source={row.namespace}
              size="sm"
              labelled
            />
            {sourceName(row.namespace)}
            <span class="font-normal text-text-muted">{row.label}</span>
          </span>
        </th>
        <td class="text-right text-text-secondary tabular-nums">{row.entries.toLocaleString()}</td>
        {#each sources as { namespace: other }}
          {const count = $derived(row.mapped[other] ?? 0)}
          <td class="text-right whitespace-nowrap tabular-nums">
            {#if other === row.namespace}
              <span class="text-text-disabled">&mdash;</span>
            {:else}
              <a
                href={mayCompose() && count < row.entries ? missing(row.namespace, row, other) : undefined}
                title={`${count.toLocaleString()} of ${row.entries.toLocaleString()} ${row.label} entries on ${sourceName(row.namespace)} are mapped to ${sourceName(other)}`}
                class={count ? "[&[href]]:hover:text-accent" : "text-text-muted [&[href]]:hover:text-accent"}
              >
                {percent(count, row.entries)}
                <span class="ml-2 inline-block w-14 text-meta text-text-muted">{count.toLocaleString()}</span>
              </a>
            {/if}
          </td>
        {/each}
      </tr>
    {/each}
  </Table>
</section>
