<script lang="ts">
import { Chip, type ChipTone } from "@trakkin/svelte";
import type { Change } from "#/lib/api/generated/client.ts";

type Props = { change: Change };

const changes: Record<Change, { label: string; tone: ChipTone }> = {
  added: { label: "New", tone: "success" },
  updated: { label: "Updated", tone: "neutral" },
  removed: { label: "Removed", tone: "danger" },
};

let { change }: Props = $props();

const { label, tone } = $derived(changes[change]);
</script>

<Chip {tone}>{label}</Chip>
