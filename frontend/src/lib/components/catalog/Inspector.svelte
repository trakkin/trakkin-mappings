<script lang="ts">
import type { ComposeQuery } from "$/lib/api/generated/client";
import { composing, openComposer } from "$/lib/state/compose";
import { afterNavigate, goto } from "$app/navigation";
import { ChevronLeft, ChevronRight, X } from "@lucide/svelte";
import { Dialog, IconButton } from "@trakkin/svelte";
import type { Snippet } from "svelte";
import { MediaQuery } from "svelte/reactivity";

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

const wide = new MediaQuery("min-width: 80rem");
let panel = $state<HTMLElement>();

afterNavigate(() => {
  if (!panel) return;
  panel.focus({ preventScroll: true });
  const selected = document.querySelector('a[aria-current="true"]');
  (selected?.closest("tr") ?? selected)?.scrollIntoView({ block: "nearest" });
});

function close() {
  const trigger = rows[index]?.href;
  void goto(back, { noScroll: true }).then(() => {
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
  if (wide.current && e.key === "Escape") {
    e.preventDefault();
    close();
    return;
  }
  if (e.key === "e" && edit) {
    e.preventDefault();
    openComposer(edit);
    return;
  }
  const to = e.key === "j" || e.key === "ArrowRight" ? next : e.key === "k" || e.key === "ArrowLeft" ? previous : null;
  if (to) {
    e.preventDefault();
    void goto(to, { noScroll: true });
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
      onclick={() => previous && goto(previous, { noScroll: true })}
      label="Previous"
      title="Previous (k)"
      aria-keyshortcuts="k ArrowLeft"
    />
    {#if index >= 0}
      <span
        class="min-w-10 text-center tabular-nums whitespace-nowrap"
        aria-live="polite">{index + 1} / {rows.length}</span
      >
    {/if}
    <IconButton
      icon={ChevronRight}
      size="sm"
      variant="ghost"
      disabled={!next}
      onclick={() => next && goto(next, { noScroll: true })}
      label="Next"
      title="Next (j)"
      aria-keyshortcuts="j ArrowRight"
    />
  </div>
{/snippet}

{#snippet content()}
  <Dialog.Body class="@container space-y-(--section-gap) [scrollbar-gutter:stable]">{@render children()}</Dialog.Body>
  {#if actions}
    <Dialog.Footer>{@render actions()}</Dialog.Footer>
  {/if}
{/snippet}

{#if wide.current}
  <aside
    aria-label={title}
    bind:this={panel}
    tabindex="-1"
    class="inspector absolute inset-y-0 right-0 flex w-(--inspector-width) flex-col border-l border-border-strong bg-surface-panel outline-none"
  >
    <header
      class="flex shrink-0 items-center justify-between gap-3 border-b border-border-subtle px-(--dialog-padding) py-(--toolbar-padding)"
    >
      <h2 class="flex min-h-(--control-height-md) items-center text-heading font-semibold">{title}</h2>
      <div class="control-group">
        {@render navigation()}
        <IconButton
          size="sm"
          label="Close details"
          onclick={close}
          icon={X}
        />
      </div>
    </header>
    {@render content()}
  </aside>
{:else}
  <Dialog.Root
    open
    onOpenChange={(open) => {
      if (!open) close();
    }}
  >
    <Dialog.Drawer aria-describedby={undefined}>
      <Dialog.Header
        {title}
        closeLabel="Close details"
        onclose={close}
        actions={navigation}
      />
      {@render content()}
    </Dialog.Drawer>
  </Dialog.Root>
{/if}
