<script lang="ts">
import { MappingOperator } from "@trakkin/mapping-editor";
import { Chip } from "@trakkin/svelte";
import Artwork from "#/lib/components/catalog/Artwork.svelte";
import { sourceOf } from "#/lib/components/catalog/outline.ts";
import SourceTile from "#/lib/components/catalog/SourceTile.svelte";
import { sideDetail, type Side } from "#/lib/components/mappings/pair.ts";

type Props = { left: Side[]; right: Side[]; operator: string; note?: string };

let { left, right, operator, note }: Props = $props();
</script>

{#snippet side([shown, ...others]: Side[], position: string)}
  {const { entry } = $derived(shown)}
  {const title = $derived(entry.title || entry.reference)}
  {const detail = $derived(sideDetail(shown))}
  <div class={["flex min-w-0 items-center gap-3", position]}>
    <Artwork
      {entry}
      class="@max-xl:hidden"
    />
    <div
      class="grid min-w-0 grow grid-cols-[auto_fit-content(70%)_minmax(0,1fr)] items-center gap-x-1.5 @xl:grid-cols-[auto_minmax(0,1fr)] @xl:gap-y-0.5"
    >
      <p class="col-start-2 flex min-w-0 items-center gap-1.5 @xl:col-span-2 @xl:col-start-1">
        <span
          class="truncate font-medium"
          {title}
        >
          {title}
        </span>
        {#if others.length}<Chip size="xs">+{others.length}</Chip>{/if}
      </p>
      <span class="col-start-1 row-start-1 flex @xl:row-start-2">
        <SourceTile
          source={sourceOf(entry.reference)}
          size="sm"
        />
      </span>
      <p
        class="truncate text-meta text-text-muted tabular-nums"
        title={detail}
      >
        {detail}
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
