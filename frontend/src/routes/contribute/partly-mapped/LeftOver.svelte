<script lang="ts">
import { Panel } from "@trakkin/svelte";
import { leftOver, sourceOf, type Node } from "#/lib/components/catalog/outline.ts";
import SourceTile from "#/lib/components/catalog/SourceTile.svelte";
import { formatDate } from "#/lib/format.ts";
import { mayCompose } from "#/lib/state/compose.ts";
import { sourceName } from "#/lib/state/sources.ts";

type Props = { sides: { reference: string; root: Node }[]; chosen: Node[][] };

let { sides, chosen = $bindable() }: Props = $props();

let latest: Node | undefined;

const columns = $derived(
  sides.map(({ reference, root }, side) => {
    const groups = leftOver(root, sourceOf(sides[1 - side].reference));
    return { source: sourceOf(reference), groups, nodes: groups.flatMap(({ nodes }) => nodes) };
  }),
);

function choose(side: number, changed: Node[], on: boolean) {
  const picked = new Set(chosen[side]);
  for (const node of changed) {
    if (on) picked.add(node);
    else picked.delete(node);
  }
  chosen = chosen.with(
    side,
    columns[side].nodes.filter((node) => picked.has(node)),
  );
}

function toggle(side: number, node: Node, range: boolean) {
  const { nodes } = columns[side];
  const [start, end] = [range && latest ? nodes.indexOf(latest) : -1, nodes.indexOf(node)];
  const reached = start < 0 ? [node] : nodes.slice(Math.min(start, end), Math.max(start, end) + 1);
  choose(side, reached, !chosen[side].includes(node));
  latest = node;
}
</script>

<Panel class="grid grid-cols-2 divide-x divide-border-subtle overflow-hidden text-label">
  {#each columns as { source, groups, nodes }, side}
    <div class="min-w-0">
      <p class="flex h-9 items-center gap-2 bg-white/2 px-3 font-medium">
        <SourceTile
          {source}
          size="sm"
          labelled
        />
        <span class="truncate">{sourceName(source)}</span>
        <span class="ml-auto text-meta font-normal text-text-muted tabular-nums">{nodes.length}</span>
      </p>
      {#each groups as { within, nodes: inside } (within)}
        {#if within}
          {const all = $derived(inside.every((node) => chosen[side].includes(node)))}
          <button
            type="button"
            aria-pressed={all}
            disabled={!mayCompose()}
            class="block w-full truncate border-t border-border-subtle px-3 py-1.5 text-left text-meta font-medium text-text-muted enabled:cursor-pointer enabled:hover:bg-white/4 enabled:hover:text-text-primary"
            onclick={() => choose(side, inside, !all)}
          >
            {within}
          </button>
        {/if}
        {#each inside as node (node)}
          {const on = $derived(chosen[side].includes(node))}
          {const date = $derived(node.date ? formatDate(node.date) : "")}
          {const name = $derived(node.name === node.label ? date : node.name)}
          <button
            type="button"
            aria-pressed={on}
            aria-label={[within, node.label, name].filter(Boolean).join(" \u00b7 ")}
            title={[name, name !== date && date].filter(Boolean).join(" \u00b7 ")}
            disabled={!mayCompose()}
            class={[
              "flex h-8 w-full items-center gap-2.5 px-3 text-left enabled:cursor-pointer",
              on ? "bg-accent/12 text-accent" : "enabled:hover:bg-white/4",
            ]}
            onclick={({ shiftKey }) => toggle(side, node, shiftKey)}
          >
            <span class={["min-w-5 shrink-0 text-right text-meta tabular-nums", !on && "text-text-muted"]}>
              {node.value}
            </span>
            <span class="truncate">{name}</span>
          </button>
        {/each}
      {:else}
        <p class="border-t border-border-subtle px-3 py-2 text-text-muted">Nothing left over</p>
      {/each}
    </div>
  {/each}
</Panel>
