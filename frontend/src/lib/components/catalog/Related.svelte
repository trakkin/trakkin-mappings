<script lang="ts">
import type { LucideIcon } from "@lucide/svelte";
import { Button, Chip, Panel, SectionHeading } from "@trakkin/svelte";
import type { Row } from "#/lib/api/generated/client.ts";
import Result from "#/lib/components/catalog/Result.svelte";

type Props = {
  title: string;
  icon: LucideIcon;
  rows: Row[];
  more?: string | null;
  empty?: string;
};

let { title, icon, rows, more, empty = "No entries." }: Props = $props();
</script>

<section class="space-y-2">
  <SectionHeading
    {icon}
    level={3}
  >
    {title}
    {#if rows.length}<Chip size="xs">{rows.length}{more ? "+" : ""}</Chip>{/if}
  </SectionHeading>
  {#if rows.length}
    <Panel class="divide-y divide-border-subtle overflow-hidden">
      {#each rows as row}
        <div class="interactive-row px-3 py-2">
          <Result
            content={row.content}
            href={row.href}
            detail={row.detail}
          />
        </div>
      {/each}
    </Panel>
  {:else}
    <p class="text-label text-text-muted">{empty}</p>
  {/if}
  {#if more}<Button
      href={more}
      size="sm"
    >
      Browse all mappings
    </Button>{/if}
</section>
