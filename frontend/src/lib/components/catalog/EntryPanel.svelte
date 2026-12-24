<script lang="ts">
import Database from "@lucide/svelte/icons/database";
import { Chip, SectionHeading } from "@trakkin/svelte";
import type { Snippet } from "svelte";
import type { EntryDetails } from "#/lib/api/generated/client.ts";
import Connections from "#/lib/components/catalog/Connections.svelte";
import EntryHeader from "#/lib/components/catalog/EntryHeader.svelte";
import { entryGroups, outline } from "#/lib/components/catalog/outline.ts";

type Props = { details: EntryDetails; href: (to: string) => string; children?: Snippet };

let { details, href, children }: Props = $props();
</script>

<EntryHeader
  entry={details.entry}
  status={details.status}
/>
{#if details.state !== "Present"}<Chip tone="warning">{details.state}</Chip>{/if}
<Connections
  groups={entryGroups(details, outline(details))}
  entries={details.entries}
  {href}
/>
{@render children?.()}
{#if details.metadata.length}
  <section class="space-y-2">
    <SectionHeading
      level={3}
      icon={Database}
    >
      Source metadata
    </SectionHeading>
    <dl class="flex flex-wrap overflow-hidden rounded-panel border border-border-subtle">
      {#each details.metadata as [field, value]}
        <div
          class={[
            "min-w-0 grow px-3 py-2.5 wrap-anywhere shadow-[1px_0_var(--border-subtle),0_1px_var(--border-subtle)]",
            value.length > 36 ? "basis-full" : "basis-1/2",
          ]}
        >
          <dt class="text-meta text-text-muted first-letter:uppercase">{field.replaceAll("_", " ")}</dt>
          <dd class="mt-0.5 text-label text-text-primary">{value}</dd>
        </div>
      {/each}
    </dl>
  </section>
{/if}
