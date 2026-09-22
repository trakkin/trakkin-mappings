<script lang="ts">
import type { Row } from "$/lib/api/generated/client";
import Result from "$/lib/components/catalog/Result.svelte";
import PagedList from "$/lib/components/layout/PagedList.svelte";
import { SearchX } from "@lucide/svelte";
import { EmptyState } from "@trakkin/svelte";

type Props = {
  rows: Row[];
  total?: number | null;
  selected: string;
  next: string | null;
  back: string;
  empty?: string;
};

let { rows, total, selected, back, next, empty = "No results" }: Props = $props();
</script>

<PagedList
  label="Results pagination"
  {next}
  {back}
  count={rows.length}
  {total}
  pinned={!!selected}
>
  {#if rows.length}
    <div class="@container">
      <table class="w-full table-fixed text-left text-label">
        <thead
          class="sticky top-0 z-10 bg-surface-raised text-meta text-text-muted shadow-[0_1px_var(--border-subtle)]"
        >
          <tr>
            <th
              scope="col"
              class="page-gutter py-1.5 font-medium">Mapping</th
            >
          </tr>
        </thead>
        <tbody>
          {#each rows as row (row.key)}
            <tr
              data-page-row
              class={[
                "interactive-row border-b border-border-subtle",
                row.key === selected && "bg-accent/5 shadow-[inset_2px_0_var(--accent)]",
              ]}
            >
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
              </th>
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
