<script
  module
  lang="ts"
>
import type { Side } from "#/lib/components/mappings/pair.ts";

export type PairTableRow = {
  key: string;
  href: string;
  left: Side;
  right: Side;
  operator: string;
  note?: string;
  reasons?: string[];
  selectable?: boolean;
};
</script>

<script lang="ts">
import ChevronRight from "@lucide/svelte/icons/chevron-right";
import { Checkbox, Chip } from "@trakkin/svelte";
import PairRow from "#/lib/components/mappings/PairRow.svelte";

type Props = {
  label: string;
  rows: PairTableRow[];
  selected: string;
  reasons?: string;
  checked?: string[];
  /** How many more rows can be checked. */
  room?: number;
};

let { label, rows, selected, reasons, checked = $bindable(), room = Infinity }: Props = $props();

const choices = $derived(rows.filter(({ selectable = true }) => selectable).map(({ key }) => key));
const onPage = $derived(choices.filter((key) => checked?.includes(key)).length);
const available = $derived(Math.min(choices.length, onPage + Math.max(room, 0)));

function check(key: string, value: boolean) {
  checked = value ? [...(checked ?? []), key] : checked?.filter((other) => other !== key);
}

function checkAll(value: boolean) {
  const others = checked?.filter((key) => !choices.includes(key)) ?? [];
  checked = value ? [...others, ...choices.slice(0, available)] : others;
}
</script>

<div
  role="table"
  aria-label={label}
  class="@container text-label"
>
  <div
    role="row"
    data-page-header
    class="page-gutter sticky top-0 z-10 flex h-8 items-center gap-4 border-b border-border-subtle bg-surface-raised text-meta font-medium text-text-muted"
  >
    {#if checked}
      <span role="columnheader">
        <Checkbox
          aria-label={`Select ${available} on this page`}
          checked={!!available && onPage === available}
          indeterminate={onPage > 0 && onPage < available}
          disabled={!available}
          onCheckedChange={(value) => checkAll(value === true)}
        />
      </span>
    {/if}
    <span
      role="columnheader"
      class="min-w-0 flex-1 truncate"
    >
      {label}
    </span>
    {#if reasons}
      <span
        role="columnheader"
        class="w-76 @max-5xl:hidden"
      >
        {reasons}
      </span>
    {/if}
    <span class="w-4"></span>
  </div>
  {#each rows as { key, href, left, right, operator, note, reasons: found } (key)}
    <div
      role="row"
      data-page-row
      class={[
        "page-gutter relative flex h-14 items-center gap-4 border-b border-border-subtle/60 transition-colors",
        key === selected ? "bg-accent/6 shadow-[inset_2px_0_var(--accent)]" : "hover:bg-white/3",
      ]}
    >
      <a
        {href}
        data-sveltekit-reset="false"
        aria-label={`Inspect ${left.entry.title || left.entry.reference} ${operator} ${right.entry.title || right.entry.reference}`}
        aria-current={key === selected ? "true" : undefined}
        class="absolute inset-0 z-1 outline-none focus-visible:ring-2 focus-visible:ring-accent focus-visible:ring-inset"
      ></a>
      {#if checked}
        {const chosen = $derived(checked.includes(key))}
        <span
          role="cell"
          class="relative z-1"
        >
          <Checkbox
            aria-label={`Select ${left.entry.title || left.entry.reference}`}
            checked={chosen}
            disabled={!chosen && (room < 1 || !choices.includes(key))}
            onCheckedChange={(value) => check(key, value === true)}
          />
        </span>
      {/if}
      <div
        role="cell"
        class="flex min-w-0 flex-1"
      >
        <PairRow
          {left}
          {right}
          {operator}
          {note}
        />
      </div>
      {#if reasons}
        <span
          role="cell"
          class="flex w-76 gap-1 overflow-hidden whitespace-nowrap @max-5xl:hidden"
        >
          {#each found?.slice(0, 3) as reason}<Chip size="xs">{reason}</Chip>{/each}
        </span>
      {/if}
      <ChevronRight
        size={16}
        class="shrink-0 text-text-muted"
        aria-hidden="true"
      />
    </div>
  {/each}
</div>
