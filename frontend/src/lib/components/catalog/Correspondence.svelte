<script lang="ts">
import GitCompareArrows from "@lucide/svelte/icons/git-compare-arrows";
import TableProperties from "@lucide/svelte/icons/table-properties";
import { Button, Notice, SectionHeading, Table } from "@trakkin/svelte";
import type { Snippet } from "svelte";
import type { Comparison, Correspondence } from "#/lib/api/generated/client.ts";
import MappingRecord from "#/lib/components/catalog/MappingRecord.svelte";
import PairDetails from "#/lib/components/catalog/PairDetails.svelte";

type Props = { view: Correspondence; preview?: Comparison | null; children?: Snippet };

let { view, preview, children }: Props = $props();
</script>

<PairDetails
  pair={view}
  label={view.label}
  relation={view.relation}
/>
{#if preview?.labels.length}
  <section class="space-y-2">
    <SectionHeading
      level={3}
      icon={TableProperties}
    >
      Entry comparison
    </SectionHeading>
    <Table
      label="Entry comparison"
      class="table-fixed"
    >
      {#snippet headings()}
        <th>Field</th>
        <th>Left</th>
        <th>Right</th>
      {/snippet}
      {#each preview.labels as [label, left, right]}
        {const different = $derived(left.toLowerCase() !== right.toLowerCase())}
        <tr class="wrap-anywhere whitespace-normal">
          <th
            scope="row"
            class="text-meta font-medium text-text-muted"
          >
            {label}
          </th>
          <td>{left}</td>
          <td class={different ? "font-medium text-warning" : undefined}>
            {right}{#if different}<span class="sr-only"> (differs from the left entry)</span>{/if}
          </td>
        </tr>
      {/each}
    </Table>
  </section>
{/if}
{@render children?.()}
{#snippet interval(item: Correspondence["segments"][number]["origin"])}
  <div class="min-w-0 wrap-anywhere">
    {#if item.source_url}
      <a
        href={item.source_url}
        target="_blank"
        rel="noopener noreferrer"
        class="hover:text-accent"
      >
        {item.label}
      </a>
    {:else}{item.label}{/if}
    <p class="text-meta text-text-muted">{item.reference}</p>
    <code>{item.extent}</code>
  </div>
{/snippet}
{#if !view.coverage}
  <Notice tone="warning">Trakkin couldn't resolve the positions in this mapping.</Notice>
{:else if view.collective}
  <section class="space-y-2">
    <SectionHeading
      level={3}
      icon={GitCompareArrows}
    >
      Collective coverage
    </SectionHeading>
    <p class="text-label text-text-muted">These groups correspond as a whole.</p>
    <div class="grid grid-cols-2 gap-3">
      {#each view.collective as side, i}
        <div class="min-w-0 space-y-2">
          <h3>{i ? "Target" : "Origin"} ({view.coverage[i]})</h3>
          {#each side as item}{@render interval(item)}{/each}
          {#if side.length < view.coverage[i]}
            <p class="text-label text-text-muted">Showing the first {side.length} intervals.</p>
          {/if}
        </div>
      {/each}
    </div>
  </section>
{:else if view.positional && view.structural}
  <section class="space-y-3">
    <SectionHeading
      level={3}
      icon={GitCompareArrows}
    >
      {view.alignment_label}
    </SectionHeading>
    {#if view.overview}
      <div class="space-y-1">
        {#each view.overview as bands, i}
          <div class="flex items-center gap-px">
            <span class="text-label text-text-muted w-16">{i ? "Target" : "Origin"}</span>
            {#each bands as band}
              <span
                style:flex-grow={band.percent}
                class="h-2 rounded-sm bg-accent/50 odd:bg-info/60"
                title={band.label}
              ></span>
            {/each}
          </div>
        {/each}
      </div>
    {/if}
    <Table
      label={view.alignment_label}
      class="table-fixed"
    >
      {#snippet headings()}
        <th class="w-10">#</th>
        <th>Canonical origin</th>
        <th>Canonical target</th>
      {/snippet}
      {#each view.segments as segment}
        <tr class="whitespace-normal">
          <th
            scope="row"
            class="text-label text-text-muted py-2"
          >
            {segment.number}
          </th>
          <td class="py-2 pr-2">{@render interval(segment.origin)}</td>
          <td class="py-2">{@render interval(segment.target)}</td>
        </tr>
      {:else}
        <tr>
          <td
            colspan="3"
            class="text-label text-text-muted"
          >
            No segments on this page.
          </td>
        </tr>
      {/each}
    </Table>
    {#if view.more}
      <Button href={view.more}>Next segments</Button>
    {:else if view.remaining}
      <p class="text-label text-text-muted">Showing the first {view.segments.length} segments.</p>
    {/if}
  </section>
{/if}
{#each view.warnings as warning}
  <Notice tone="warning">{warning}</Notice>
{/each}
{#each view.annotations as annotation}
  <p class="wrap-anywhere">{annotation}</p>
{/each}
<MappingRecord
  title="Mapping record"
  text={view.raw}
  provenance={view.provenance}
/>
