<script lang="ts">
import { page } from "$app/state";
import Database from "@lucide/svelte/icons/database";
import GitCompareArrows from "@lucide/svelte/icons/git-compare-arrows";
import ListTree from "@lucide/svelte/icons/list-tree";
import Network from "@lucide/svelte/icons/network";
import { Button, Chip, Panel, SectionHeading } from "@trakkin/svelte";
import type { Entity } from "#/lib/api/generated/client.ts";
import Media from "#/lib/components/catalog/Media.svelte";
import Related from "#/lib/components/catalog/Related.svelte";

type Props = { entity: Entity; status?: string };

let { entity, status }: Props = $props();

const structure = $derived.by(() => {
  const url = new URL(page.url.href);
  url.searchParams.set("structure", "true");
  url.hash = "structure";
  return url.href;
});
</script>

<Panel class="space-y-3 p-4">
  <Media
    media={entity.media}
    expanded
  />
  {#if entity.state !== "Present"}<Chip tone="warning">{entity.state}</Chip>{/if}
  {#if status}<p class="border-t pt-3 text-label text-text-secondary">{status}</p>{/if}
</Panel>

{#if entity.metadata.length}
  <section class="space-y-2">
    <SectionHeading
      level={3}
      icon={Database}
    >
      Source metadata
    </SectionHeading>
    <dl class="flex flex-wrap overflow-hidden rounded-panel border">
      {#each entity.metadata as [field, value]}
        <div
          class={[
            "min-w-0 grow px-3 py-2.5 wrap-anywhere shadow-[1px_0_var(--border-subtle),0_1px_var(--border-subtle)]",
            value.length > 36 ? "basis-full" : "basis-1/2",
          ]}
        >
          <dt
            class="text-meta text-text-muted first-letter:uppercase"
            title={field}
          >
            {field.replaceAll("_", " ")}
          </dt>
          <dd class="mt-0.5 text-label text-text-primary">{value}</dd>
        </div>
      {/each}
    </dl>
  </section>
{/if}

<Related
  title="Reviewed mappings"
  icon={GitCompareArrows}
  rows={entity.mappings}
  more={entity.more}
  empty="No reviewed mappings for this entry."
/>

{#if entity.related.length}
  <Related
    title="Native relations"
    icon={Network}
    rows={entity.related}
  />
{/if}

{#if entity.targets.length}
  <section
    id="structure"
    class="space-y-2"
  >
    <SectionHeading
      level={3}
      icon={ListTree}
    >
      Native structure
    </SectionHeading>
    <div class="control-group flex-wrap">
      <span class="text-label text-text-muted">Targets</span>
      {#each entity.targets as target}<Chip size="xs">{target}</Chip>{/each}
      {#if !entity.children}<Button
          class="ml-auto"
          size="sm"
          href={structure}
        >
          Show known children
        </Button>{/if}
    </div>
    {#if entity.children}
      <Related
        title="Known children"
        icon={ListTree}
        rows={entity.children}
      />
      {#if entity.children.length === 24}<p class="text-meta text-text-muted">Showing up to 24 items.</p>{/if}
    {/if}
  </section>
{/if}
