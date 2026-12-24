<script lang="ts">
import { goto } from "$app/navigation";
import ArrowLeft from "@lucide/svelte/icons/arrow-left";
import ChevronRight from "@lucide/svelte/icons/chevron-right";
import Ellipsis from "@lucide/svelte/icons/ellipsis";
import { DropdownMenu, IconButton } from "@trakkin/svelte";

type Crumb = { label: string; href: string };
type Props = { crumbs: Crumb[] };

let { crumbs }: Props = $props();

const parents = $derived(crumbs.slice(0, -1));
const current = $derived(crumbs.at(-1));
</script>

<div class="@container min-w-40 flex-1">
  <nav
    aria-label="Catalog hierarchy"
    class="control-group min-w-0"
  >
    <IconButton
      size="sm"
      label="Back one catalog level"
      icon={ArrowLeft}
      href={parents.at(-1)?.href}
    />
    <div class={parents.length <= 3 ? "@xl:hidden" : undefined}>
      <DropdownMenu.Root>
        <DropdownMenu.Trigger>
          {#snippet child({ props })}
            <IconButton
              {...props}
              size="sm"
              icon={Ellipsis}
              label="Parent locations"
              variant="ghost"
            />
          {/snippet}
        </DropdownMenu.Trigger>
        <DropdownMenu.Content
          align="start"
          class="max-w-72"
        >
          {#each parents as { label, href }}
            <DropdownMenu.Item onSelect={() => void goto(href)}>
              <span
                class="truncate"
                title={label}
              >
                {label}
              </span>
            </DropdownMenu.Item>
          {/each}
        </DropdownMenu.Content>
      </DropdownMenu.Root>
    </div>
    {#if parents.length <= 3}
      <div class="hidden max-w-4/5 min-w-0 items-center gap-1 @xl:flex">
        {#each parents as { label, href }, index}
          {#if index}<ChevronRight
              size={12}
              class="shrink-0 text-text-disabled"
              aria-hidden="true"
            />{/if}
          <a
            {href}
            class="min-w-0 truncate rounded-control px-1.5 py-1 text-label text-text-muted hover:bg-white/4 hover:text-text-primary"
            title={label}
          >
            {label}
          </a>
        {/each}
      </div>
    {/if}
    <ChevronRight
      size={12}
      class="shrink-0 text-text-disabled"
      aria-hidden="true"
    />
    <span
      aria-current="page"
      class="min-w-0 truncate text-label font-semibold text-text-primary"
      title={current?.label}
    >
      {current?.label}
    </span>
  </nav>
</div>
