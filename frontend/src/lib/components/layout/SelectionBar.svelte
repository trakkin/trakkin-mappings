<script lang="ts">
import X from "@lucide/svelte/icons/x";
import { IconButton } from "@trakkin/svelte";
import type { Snippet } from "svelte";

type Props = { disabled?: boolean; onclear: () => void; children: Snippet };

let { disabled, onclear, children }: Props = $props();
</script>

<div class="control-group">
  <IconButton
    icon={X}
    variant="ghost"
    size="sm"
    label="Clear selection"
    {disabled}
    onclick={onclear}
  />
  {@render children()}
</div>
