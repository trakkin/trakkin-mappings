<script lang="ts">
import { goto } from "$app/navigation";
import { navigating, page } from "$app/state";
import { Pagination } from "@trakkin/svelte";
import type { Snippet } from "svelte";
import { composing } from "#/lib/state/compose.ts";
import { pageSize, pagination, resultRange } from "#/lib/state/pagination.ts";

type Props = {
  label: string;
  count: number;
  limit: number;
  total?: number | null;
  back: string;
  next?: string | null;
  pinned?: boolean;
  actions?: Snippet;
  children: Snippet;
};

let { label, count, limit, total, back, next, pinned, actions, children }: Props = $props();

const current = $derived(new URL(back, page.url.href));
const pages = $derived(pagination(current, limit, count, next, total));
let list: HTMLDivElement;

$effect(() => {
  pages.remember?.();
});

$effect(() => {
  if (pinned || !count || navigating.to || composing()) return;
  const row = list.querySelector("[data-page-row]");
  if (!row) return;
  let timer: ReturnType<typeof setTimeout>;
  const observer = new ResizeObserver(() => {
    clearTimeout(timer);
    const header = list.querySelector("[data-page-header]")?.getBoundingClientRect().height ?? 0;
    const height = list.clientHeight - header;
    const rowHeight = Math.ceil(row.getBoundingClientRect().height);
    if (!rowHeight || height <= 0) return;
    const size = pageSize(height, rowHeight);
    if (size === limit || (!pages.next && size >= count && !pages.previous)) return;
    timer = setTimeout(() => {
      const target = new URL(current);
      target.searchParams.set("limit", String(size));
      if (target.searchParams.has("page"))
        target.searchParams.set("page", String(Math.floor((pages.pageIndex * limit) / size)));
      void goto(target, { replace: true, reset: false });
    }, 120);
  });
  observer.observe(list);
  observer.observe(row);
  return () => {
    clearTimeout(timer);
    observer.disconnect();
  };
});
</script>

<div
  bind:this={list}
  data-page-scroll
  class="min-h-0 flex-1 overflow-auto overscroll-contain"
>
  {@render children()}
</div>
{#if count || pages.previous || pages.next || actions}
  <footer
    class="page-gutter flex shrink-0 flex-wrap items-center justify-between gap-x-3 gap-y-2 border-t border-border-subtle py-2 text-meta text-text-muted"
  >
    {#if actions}
      {@render actions()}
    {:else}
      <span
        aria-live="polite"
        class="tabular-nums"
      >
        {resultRange(pages, count, total)}
      </span>
    {/if}
    <Pagination
      {label}
      class="ml-auto"
      pageIndex={pages.pageIndex}
      loading={!!navigating.to}
      hasNext={!!pages.next}
      onprevious={() => pages.previous && goto(pages.previous)}
      onnext={() => pages.next && goto(pages.next)}
    />
  </footer>
{/if}
