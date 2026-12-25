<script lang="ts">
import { afterNavigate, goto } from "$app/navigation";
import ChevronLeft from "@lucide/svelte/icons/chevron-left";
import ChevronRight from "@lucide/svelte/icons/chevron-right";
import { IconButton, Inspector } from "@trakkin/svelte";
import type { Snippet } from "svelte";
import type { ComposeQuery } from "#/lib/api/generated/client.ts";
import { composing, openComposer } from "#/lib/state/compose.ts";

type Props = {
  title: string;
  back: string;
  rows: { href: string }[];
  index: number;
  previous?: string | null;
  next?: string | null;
  edit?: ComposeQuery | null;
  children: Snippet;
  actions?: Snippet;
};

let {
  title,
  back,
  rows,
  index,
  previous = rows[index - 1]?.href,
  next = index >= 0 ? rows[index + 1]?.href : undefined,
  edit,
  children,
  actions,
}: Props = $props();

let panel = $state<HTMLElement>();

afterNavigate(({ shallow }) => {
  if (shallow || !panel) return;
  panel.focus({ preventScroll: true });
  const selected = document.querySelector('a[aria-current="true"]');
  (selected?.closest("[data-page-row]") ?? selected)?.scrollIntoView({ block: "nearest" });
});

function close() {
  const trigger = rows[index]?.href;
  void goto(back, { reset: false }).then(() => {
    if (!trigger) return;
    const link = Array.from(document.links).find((item) => item.getAttribute("href") === trigger);
    link?.focus({ preventScroll: true });
    link?.scrollIntoView({ block: "nearest" });
  });
}

function key(e: KeyboardEvent) {
  if (
    composing() ||
    e.isComposing ||
    e.shiftKey ||
    e.defaultPrevented ||
    e.ctrlKey ||
    e.metaKey ||
    e.altKey ||
    (e.target instanceof HTMLElement &&
      (e.target.isContentEditable || e.target.closest("input, textarea, select, [role=combobox], [role=menu]")))
  )
    return;
  if (e.key === "e" && edit) {
    e.preventDefault();
    openComposer(edit);
    return;
  }
  const to = e.key === "j" || e.key === "ArrowRight" ? next : e.key === "k" || e.key === "ArrowLeft" ? previous : null;
  if (to) {
    e.preventDefault();
    void goto(to, { reset: false });
  }
}
</script>

<svelte:window onkeydown={key} />

{#snippet navigation()}
  <div
    class="control-group rounded-control border border-border-subtle bg-surface-canvas/40 text-meta text-text-secondary"
  >
    <IconButton
      icon={ChevronLeft}
      size="sm"
      variant="ghost"
      disabled={!previous}
      onclick={() => previous && goto(previous, { reset: false })}
      label="Previous"
      title="Previous (k)"
      aria-keyshortcuts="k ArrowLeft"
    />
    {#if index >= 0}
      <span
        class="min-w-10 text-center tabular-nums whitespace-nowrap"
        aria-live="polite"
      >
        {index + 1} / {rows.length}
      </span>
    {/if}
    <IconButton
      icon={ChevronRight}
      size="sm"
      variant="ghost"
      disabled={!next}
      onclick={() => next && goto(next, { reset: false })}
      label="Next"
      title="Next (j)"
      aria-keyshortcuts="j ArrowRight"
    />
  </div>
{/snippet}

<Inspector
  {title}
  bind:ref={panel}
  onclose={close}
  actions={navigation}
  footer={actions}
>
  {@render children()}
</Inspector>
