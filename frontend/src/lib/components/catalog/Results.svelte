<script lang="ts">
import SearchX from "@lucide/svelte/icons/search-x";
import { Chip, EmptyState } from "@trakkin/svelte";
import type { Snippet } from "svelte";
import type { Row } from "#/lib/api/generated/client.ts";
import Result from "#/lib/components/catalog/Result.svelte";
import PagedList from "#/lib/components/layout/PagedList.svelte";

type Props = {
  rows: Row[];
  total?: number | null;
  selected: string;
  next: string | null;
  back: string;
  actions?: Snippet;
  catalog?: boolean;
  coverage?: (key: string) => string;
  empty?: string;
  selection?: Snippet<[Row | null, number]>;
};

let {
  rows,
  total,
  selected,
  back,
  next,
  actions,
  catalog = false,
  coverage,
  selection,
  empty = "No results",
}: Props = $props();
</script>

<PagedList
  label="Results pagination"
  {next}
  {back}
  count={rows.length}
  {total}
  pinned={!!selected || !!actions}
  {actions}
>
  {#if rows.length}
    <div class="@container">
      <table class="w-full table-fixed text-left text-label">
        <thead
          class="sticky top-0 z-10 bg-surface-raised text-meta text-text-muted shadow-[0_1px_var(--border-subtle)]"
        >
          <tr>
            {#if selection}<th
                scope="col"
                class="w-9 pl-4"
              >
                {@render selection(null, 0)}
              </th>{/if}
            <th
              scope="col"
              class="page-gutter py-1.5 font-medium"
            >
              {catalog ? "Entry" : "Mapping"}
            </th>
            {#if catalog}
              <th
                scope="col"
                class="w-24 font-medium @max-xl:hidden"
              >
                Type
              </th>
              <th
                scope="col"
                class="w-16 font-medium @max-xl:hidden"
              >
                Year
              </th>
            {/if}
            {#if coverage}
              <th
                scope="col"
                class="w-28 font-medium @max-xl:hidden"
              >
                Coverage
              </th>
            {/if}
          </tr>
        </thead>
        <tbody>
          {#each rows as row, index (row.key)}
            {const entry = $derived(catalog && "entry" in row.content ? row.content.entry : null)}
            {const status = $derived(coverage?.(row.key))}
            <tr
              data-page-row
              class={[
                "interactive-row border-b border-border-subtle",
                row.key === selected && "bg-accent/5 shadow-[inset_2px_0_var(--accent)]",
              ]}
            >
              {#if selection}<td class="pl-4">{@render selection(row, index)}</td>{/if}
              <th
                scope="row"
                class="page-gutter py-1.5 font-normal"
              >
                <Result
                  content={row.content}
                  href={row.href}
                  selected={row.key === selected}
                  detail={row.detail}
                />
                {#if entry}
                  <p class="media-indent text-meta text-text-muted @xl:hidden">
                    {[entry.kind, entry.year, status].filter(Boolean).join(" \u00b7 ")}
                  </p>
                {/if}
              </th>
              {#if catalog}
                <td class="text-text-secondary @max-xl:hidden">{entry?.kind}</td>
                <td class="text-text-secondary tabular-nums @max-xl:hidden">{entry?.year}</td>
              {/if}
              {#if status}
                <td class="@max-xl:hidden">
                  <Chip
                    size="xs"
                    tone={status === "Direct" ? "success" : status === "Needs review" ? "warning" : "neutral"}
                  >
                    {status}
                  </Chip>
                </td>
              {/if}
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
  {:else}
    <EmptyState
      class="h-full"
      icon={SearchX}
      title={empty}
    />
  {/if}
</PagedList>
