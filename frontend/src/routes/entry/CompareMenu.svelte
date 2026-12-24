<script lang="ts">
import ChevronDown from "@lucide/svelte/icons/chevron-down";
import { DropdownMenu } from "@trakkin/svelte";
import SourceTile from "#/lib/components/catalog/SourceTile.svelte";
import { sourceName } from "#/lib/state/sources.ts";

type Props = { sources: string[]; source: string; onselect: (source: string | null) => void };

let { sources, source, onselect }: Props = $props();
</script>

<DropdownMenu.Root>
  <DropdownMenu.Trigger>
    {#snippet child({ props })}
      <button
        {...props}
        type="button"
        class="-ml-1.5 inline-flex h-6 max-w-full cursor-pointer items-center gap-1.5 rounded-control px-1.5 whitespace-nowrap text-text-secondary hover:bg-white/6 @max-xl:max-w-none"
      >
        <span class={["text-text-muted", source && "@max-xl:hidden"]}>Mapped to:</span>
        {#if source}
          <SourceTile
            {source}
            size="sm"
            labelled
          />
        {/if}
        <span class="truncate">{source ? sourceName(source) : "All sources"}</span>
        <ChevronDown
          size={13}
          class="shrink-0 text-text-muted"
          aria-hidden="true"
        />
      </button>
    {/snippet}
  </DropdownMenu.Trigger>
  <DropdownMenu.Content align="start">
    <DropdownMenu.Item onSelect={() => onselect(null)}>All sources</DropdownMenu.Item>
    {#each sources as source}
      <DropdownMenu.Item onSelect={() => onselect(source)}>
        <SourceTile
          {source}
          size="sm"
          labelled
        />
        {sourceName(source)}
      </DropdownMenu.Item>
    {/each}
  </DropdownMenu.Content>
</DropdownMenu.Root>
