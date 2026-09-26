<script lang="ts">
import type { RowContent, SelectionView } from "$/lib/api/generated/client";
import MappingOperator from "$/lib/components/catalog/MappingOperator.svelte";
import Media from "$/lib/components/catalog/Media.svelte";
import { ChevronRight } from "@lucide/svelte";

type Props = { content: RowContent; href?: string; detail?: string; selected?: boolean };

let { content, href, detail, selected = false }: Props = $props();

const label = $derived.by(() => {
  if ("entry" in content) return content.entry.title || content.entry.reference;
  if ("raw" in content) return content.raw;
  const { left, right, operator } = content.pair;
  return `${selectionLabel(left)} ${operator} ${selectionLabel(right)}`;
});

function selectionLabel({ media, detail, additional }: SelectionView) {
  return [media.title || media.reference, detail, additional ? `+${additional}` : ""].filter(Boolean).join(" \u00b7 ");
}
</script>

<div class="group/result @container relative isolate flex min-w-0 flex-1 items-center gap-2">
  <div class="min-w-0 flex-1">
    {#if "entry" in content}
      <Media media={content.entry} />
    {:else if "pair" in content}
      <div
        class="grid items-center gap-1 @lg:grid-cols-[minmax(0,1fr)_5rem_minmax(0,1fr)] @lg:gap-2 @3xl:grid-cols-[minmax(0,1fr)_7rem_minmax(0,1fr)]"
      >
        <Media
          {...content.pair.left}
          paired
        />
        <div class="flex items-center gap-x-2 media-indent @lg:flex-col @lg:pl-0 @lg:text-center">
          <MappingOperator value={content.pair.operator} />
          {#if detail}<span class="min-w-0 text-meta wrap-anywhere text-text-muted">{detail}</span>{/if}
        </div>
        <Media
          {...content.pair.right}
          paired
        />
      </div>
    {:else}
      <pre class="text-label">{content.raw}</pre>
    {/if}
    {#if detail && !("pair" in content)}
      <p class={["wrap-anywhere text-meta text-text-muted", "entry" in content && "media-indent"]}>
        {detail}
      </p>
    {/if}
  </div>
  {#if href}
    <a
      {href}
      data-sveltekit-noscroll
      aria-label={`Inspect ${label}`}
      aria-current={selected ? "true" : undefined}
      class="grid size-(--control-height-md) shrink-0 place-items-center rounded-control text-text-muted after:absolute after:inset-0 after:rounded-control hover:bg-white/5 hover:text-text-primary focus-visible:outline-none focus-visible:after:ring-2 focus-visible:after:ring-accent aria-current:bg-accent/10 aria-current:text-accent"
    >
      <ChevronRight
        size={16}
        aria-hidden="true"
      />
    </a>
  {/if}
</div>
