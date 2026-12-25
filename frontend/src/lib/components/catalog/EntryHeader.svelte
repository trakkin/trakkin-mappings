<script lang="ts">
import ArrowUpRight from "@lucide/svelte/icons/arrow-up-right";
import FileIcon from "@lucide/svelte/icons/file";
import { CopyButton } from "@trakkin/svelte";
import { joined } from "@trakkin/svelte/format";
import type { Entry } from "#/lib/api/generated/client.ts";
import Artwork from "#/lib/components/catalog/Artwork.svelte";
import { entryName, sourceOf } from "#/lib/components/catalog/outline.ts";
import SourceTile from "#/lib/components/catalog/SourceTile.svelte";
import { sourceName } from "#/lib/state/sources.ts";

type Part = { number: string; name: string; about: string; within: string };
type Props = { entry: Entry; status?: string | null; part?: Part };

let { entry, status, part }: Props = $props();

const source = $derived(sourceOf(entry.reference));
const about = $derived(joined(sourceName(source), entry.kind, entry.year, status));
</script>

<header class="flex items-start gap-4 pb-2">
  {#if part && !entry.image}
    <span
      class="inline-flex size-14 shrink-0 items-center justify-center rounded-panel border border-border-subtle bg-surface-raised text-heading font-semibold text-text-secondary tabular-nums"
    >
      {#if part.number}{part.number}{:else}<FileIcon size={20} />{/if}
    </span>
  {:else}
    <Artwork
      {entry}
      frame="card"
      width="w-20"
    />
  {/if}
  <div class="min-w-0 flex-1 space-y-1 self-center">
    {#if part}
      <h3 class="text-heading font-semibold wrap-anywhere">{part.name}</h3>
      <p class="text-label text-text-secondary">{part.within}</p>
      {#if part.about}<p class="text-label text-text-muted">{part.about}</p>{/if}
    {:else}
      <h3 class="text-heading font-semibold wrap-anywhere">
        {#if entry.source_url}
          <a
            href={entry.source_url}
            target="_blank"
            rel="noopener noreferrer"
            class="hover:text-accent"
          >
            {entryName(entry)}<ArrowUpRight
              size={14}
              class="ml-1 inline text-text-muted"
              aria-hidden="true"
            />
          </a>
        {:else}
          {entryName(entry)}
        {/if}
      </h3>
      {#if entry.other_title}<p class="text-label text-text-secondary">{entry.other_title}</p>{/if}
      <p class="flex items-center gap-1.5 text-label text-text-muted">
        <SourceTile
          {source}
          size="sm"
          labelled
        />{about}
      </p>
      <p class="flex items-center gap-1 text-meta text-text-muted">
        <code class="min-w-0 wrap-anywhere">{entry.reference}</code><CopyButton
          iconOnly
          value={entry.reference}
          label={`Copy reference: ${entry.reference}`}
        />
      </p>
    {/if}
  </div>
</header>
