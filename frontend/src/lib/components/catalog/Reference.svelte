<script lang="ts">
import { Chip, CopyButton } from "@trakkin/svelte";

type Props = {
  reference: string;
  detail?: string;
  additional?: number;
  expanded?: boolean;
};

let { reference, detail, additional = 0, expanded = false }: Props = $props();

const suffix = $derived(reference.lastIndexOf("/"));
</script>

<div class="flex min-w-0 flex-1 items-center gap-1.5">
  <code
    class="flex min-w-0 wrap-anywhere"
    title={reference}
  >
    {#if !expanded && suffix > 0}
      <span class="truncate">{reference.slice(0, suffix)}</span><span class="max-w-1/2 shrink-0 truncate"
        >{reference.slice(suffix)}</span
      >
    {:else}
      {reference}
    {/if}
  </code>
  {#if detail}
    <span
      class="max-w-1/2 shrink-0 truncate text-meta text-accent"
      title={detail}>{detail}</span
    >
  {/if}
  {#if additional}
    <Chip size="xs">+{additional}</Chip>
  {/if}
  <CopyButton
    iconOnly
    class={expanded
      ? undefined
      : "z-1 pointer-fine:opacity-0 pointer-fine:group-hover/result:opacity-100 pointer-fine:group-focus-within/result:opacity-100"}
    value={reference}
    label={`Copy reference: ${reference}`}
  />
</div>
