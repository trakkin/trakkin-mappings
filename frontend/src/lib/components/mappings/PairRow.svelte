<script lang="ts">
import { MappingOperator } from "@trakkin/mapping-editor";
import { Chip } from "@trakkin/svelte";
import Artwork from "#/lib/components/catalog/Artwork.svelte";
import { sourceOf } from "#/lib/components/catalog/outline.ts";
import SourceTile from "#/lib/components/catalog/SourceTile.svelte";
import { sideDetail, type Side } from "#/lib/components/mappings/pair.ts";

type Props = { left: Side; right: Side; operator: string; note?: string };

let { left, right, operator, note }: Props = $props();
</script>

{#snippet side(shown: Side, position: string)}
  {const { entry, additional } = $derived(shown)}
  {const title = $derived(entry.title || entry.reference)}
  {const detail = $derived(sideDetail(shown))}
  <div class={["flex min-w-0 items-center gap-3", position]}>
    <Artwork
      {entry}
      class="@max-xl:hidden"
    />
    <div class="flex min-w-0 items-center gap-x-1.5 @xl:block">
      <p class="flex min-w-0 items-center gap-1.5 @max-xl:order-2">
        <span
          class="truncate font-medium"
          {title}
        >
          {title}
        </span>
        {#if additional}<Chip size="xs">+{additional}</Chip>{/if}
      </p>
      <p class="flex items-center gap-1.5 text-meta text-text-muted tabular-nums @xl:mt-0.5">
        <SourceTile
          source={sourceOf(entry.reference)}
          size="sm"
        />
        <span
          class="truncate @max-xl:hidden"
          title={detail}
        >
          {detail}
        </span>
      </p>
    </div>
  </div>
{/snippet}

<div class="@container min-w-0 flex-1 text-label">
  <div
    class="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-2 @xl:grid-cols-[minmax(0,1fr)_5.5rem_minmax(0,1fr)]"
  >
    {@render side(left, "col-start-1 row-start-1")}
    <div
      class="col-start-2 row-span-2 row-start-1 flex flex-col items-center text-center text-meta whitespace-nowrap text-text-muted tabular-nums @xl:row-span-1"
    >
      <MappingOperator value={operator} />
      {#if note}<span class="@max-xl:hidden">{note}</span>{/if}
    </div>
    {@render side(right, "col-start-1 row-start-2 @xl:col-start-3 @xl:row-start-1")}
  </div>
</div>
