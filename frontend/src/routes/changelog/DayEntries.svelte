<script lang="ts">
import type { EntryChanges } from "#/lib/api/generated/client.ts";
import SourceTile from "#/lib/components/catalog/SourceTile.svelte";
import { sourceName } from "#/lib/state/sources.ts";

type Props = { changes: EntryChanges[] };

let { changes }: Props = $props();
</script>

<dl class="page-gutter grid grid-cols-2 gap-x-6 gap-y-4 py-4 @2xl:grid-cols-5">
  {#each changes as entries (entries.source)}
    <div class="min-w-0">
      <dt class="flex min-w-0 items-center gap-2 text-label font-medium text-text-secondary">
        <SourceTile
          source={entries.source}
          size="sm"
          labelled
        />
        <span class="truncate">{sourceName(entries.source)}</span>
      </dt>
      <dd class="mt-1 flex flex-wrap gap-x-2.5 text-label tabular-nums">
        {#if entries.added}
          <span
            title="Added"
            class="text-success"
          >
            +{entries.added.toLocaleString()}
          </span>
        {/if}
        {#if entries.updated}
          <span
            title="Updated"
            class="text-text-muted"
          >
            ~{entries.updated.toLocaleString()}
          </span>
        {/if}
        {#if entries.removed}
          <span
            title="Removed"
            class="text-danger"
          >
            &minus;{entries.removed.toLocaleString()}
          </span>
        {/if}
        {#if !entries.complete}<span class="text-warning">Incomplete</span>{/if}
      </dd>
    </div>
  {/each}
</dl>
