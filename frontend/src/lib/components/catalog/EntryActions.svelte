<script lang="ts">
import FolderOpen from "@lucide/svelte/icons/folder-open";
import Plus from "@lucide/svelte/icons/plus";
import { Button } from "@trakkin/svelte";
import type { GetComposerParams } from "#/lib/api/generated/client.ts";
import { composeLink } from "#/lib/state/compose.ts";

type Props = { open?: string; compose: GetComposerParams | null };

let { open, compose }: Props = $props();
</script>

{#if open}
  <Button
    icon={FolderOpen}
    href={open}
  >
    Open
  </Button>
{/if}
{#if compose}
  <Button
    {...composeLink(compose)}
    icon={Plus}
    variant="primary"
  >
    New mapping
  </Button>
{/if}
