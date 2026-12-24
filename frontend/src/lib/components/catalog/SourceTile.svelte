<script lang="ts">
import type { Covered } from "#/lib/components/catalog/outline.ts";
import { sourceIcon, sourceName } from "#/lib/state/sources.ts";

type Props = {
  source: string;
  size?: "sm" | "md";
  covered?: Covered;
  /** Whether the name is written next to it. */
  labelled?: boolean;
};

let { source, size = "md", covered, labelled = false }: Props = $props();

const name = $derived(sourceName(source));
const icon = $derived(sourceIcon(source));
const partial = $derived(covered && covered[0] < covered[1] ? covered : undefined);
const title = $derived(partial ? `${name}: ${partial[0]} of ${partial[1]}` : name);
</script>

<span
  {title}
  class={[
    "relative inline-flex shrink-0 items-center justify-center overflow-hidden rounded-control",
    size === "md" ? "size-7 border border-border-subtle bg-surface-raised" : "size-4",
  ]}
>
  {#if icon}
    <img
      src={icon}
      alt={labelled ? "" : title}
      class={["object-contain", size === "md" ? "size-4.5" : "size-4"]}
    />
  {:else}
    <span class="text-[10px] font-semibold text-text-secondary uppercase">
      {#if !labelled}<span class="sr-only">{title}</span>{/if}<span aria-hidden="true">{name.slice(0, 2)}</span>
    </span>
  {/if}
  {#if partial}
    <span class="absolute inset-x-0 bottom-0 h-0.75 bg-border-strong">
      <span
        class="block h-full bg-warning"
        style:width={`${(100 * partial[0]) / partial[1]}%`}
      ></span>
    </span>
  {/if}
</span>
