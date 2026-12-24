<script lang="ts">
import type { Snippet } from "svelte";
import type { ClassValue } from "svelte/elements";

type Props = { class: ClassValue; children: Snippet };

let { class: className, children }: Props = $props();
</script>

<div
  role="row"
  data-page-header
  class={[
    "sticky top-0 z-10 h-8 items-center gap-x-4 border-b border-border-subtle bg-surface-raised text-meta font-medium text-text-muted",
    className,
  ]}
>
  {@render children()}
</div>
