<script
  module
  lang="ts"
>
import type { Change } from "#/lib/api/generated/client.ts";
import type { Side } from "#/lib/components/mappings/pair.ts";

export type PairTableRow = {
  key: string;
  href: string;
  change?: Change;
  left: Side[];
  right: Side[];
  operator: string;
  note?: string;
  warnings?: string[];
  reasons?: string[];
  selectable?: boolean;
};
</script>

<script lang="ts">
import ChevronRight from "@lucide/svelte/icons/chevron-right";
import TriangleAlert from "@lucide/svelte/icons/triangle-alert";
import { Checkbox, Chip } from "@trakkin/svelte";
import ListHeader from "#/lib/components/layout/ListHeader.svelte";
import ListRow from "#/lib/components/layout/ListRow.svelte";
import ChangeChip from "#/lib/components/mappings/ChangeChip.svelte";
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

const changes = $derived(rows.some(({ change }) => change));
const choices = $derived(rows.filter(({ selectable = true }) => selectable).map(({ key }) => key));
const onPage = $derived(choices.filter((key) => checked?.includes(key)).length);
const available = $derived(Math.min(choices.length, onPage + Math.max(room, 0)));

function name(side: Side[]) {
  return side.map(({ entry }) => entry.title || entry.reference).join(", ");
}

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
  <ListHeader class="page-gutter flex">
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
    {#if changes}
      <span
        role="columnheader"
        class="w-18"
      >
        Change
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
  </ListHeader>
  {#each rows as { key, href, change, left, right, operator, note, warnings, reasons: found } (key)}
    <ListRow
      {href}
      label={left.length ? `${name(left)} ${operator} ${name(right)}` : key}
      selected={key === selected}
      class="page-gutter flex h-14"
    >
      {#if checked}
        {const chosen = $derived(checked.includes(key))}
        <span
          role="cell"
          class="relative z-1"
        >
          <Checkbox
            aria-label={`Select ${name(left)}`}
            checked={chosen}
            disabled={!chosen && (room < 1 || !choices.includes(key))}
            onCheckedChange={(value) => check(key, value === true)}
          />
        </span>
      {/if}
      {#if change}
        <span
          role="cell"
          class="w-18 shrink-0"
        >
          <ChangeChip {change} />
        </span>
      {/if}
      <div
        role="cell"
        class="flex min-w-0 flex-1"
      >
        {#if left.length}
          <PairRow
            {left}
            {right}
            {operator}
            {note}
          />
        {:else}
          <span class="truncate text-text-muted">This mapping no longer exists</span>
        {/if}
      </div>
      {#if reasons}
        <span
          role="cell"
          class="flex w-76 gap-1 overflow-hidden whitespace-nowrap @max-5xl:hidden"
        >
          {#each found?.slice(0, 3) as reason}<Chip size="xs">{reason}</Chip>{/each}
        </span>
      {/if}
      {#if warnings?.length}
        <span
          role="cell"
          class="relative z-1 text-warning"
          title={warnings.join("\n")}
        >
          <TriangleAlert
            size={16}
            aria-hidden="true"
          />
          <span class="sr-only">Has warnings</span>
        </span>
      {/if}
      <ChevronRight
        size={16}
        class="shrink-0 text-text-muted"
        aria-hidden="true"
      />
    </ListRow>
  {/each}
</div>
