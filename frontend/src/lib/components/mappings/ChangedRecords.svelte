<script lang="ts">
type Props = { removed: string[]; added: string[] };

let { removed, added }: Props = $props();
</script>

<div
  class="overflow-hidden rounded-control border border-border-subtle bg-surface-canvas font-mono text-label text-text-secondary"
>
  {#each removed as record}
    <p class="flex gap-2 bg-danger/10 px-2.5 py-1">
      <span class="text-danger">&minus;</span><span class="wrap-anywhere whitespace-pre-wrap">{record.trim()}</span>
    </p>
  {/each}
  {#each added as record}
    <p class="flex gap-2 bg-success/10 px-2.5 py-1">
      <span class="text-success">+</span><span class="wrap-anywhere whitespace-pre-wrap">{record.trim()}</span>
    </p>
  {/each}
</div>
