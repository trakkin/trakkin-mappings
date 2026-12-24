<script lang="ts">
import type { Snippet } from "svelte";
import type { ClassValue } from "svelte/elements";

type Props = { href: string; label: string; selected: boolean; class: ClassValue; children: Snippet };

let { href, label, selected, class: className, children }: Props = $props();
</script>

<div
  role="row"
  data-page-row
  class={[
    "group/row relative items-center gap-x-4 border-b border-border-subtle/60 transition-colors",
    selected ? "bg-accent/6 shadow-[inset_2px_0_var(--accent)]" : "hover:bg-white/3",
    className,
  ]}
>
  <a
    {href}
    data-sveltekit-reset="false"
    aria-label={`Inspect ${label}`}
    aria-current={selected ? "true" : undefined}
    class="absolute inset-0 z-1 outline-none focus-visible:ring-2 focus-visible:ring-accent focus-visible:ring-inset"
  ></a>
  {@render children()}
</div>
