<script lang="ts">
import { page } from "$app/state";
import Pencil from "@lucide/svelte/icons/pencil";
import { Button } from "@trakkin/svelte";
import type { Entry } from "#/lib/api/generated/client.ts";
import type { OpenedMapping } from "#/lib/components/catalog/open.ts";
import Inspector from "#/lib/components/layout/Inspector.svelte";
import MappingPanel from "#/lib/components/mappings/MappingPanel.svelte";
import { composeLink, mayCompose } from "#/lib/state/compose.ts";
import { withParams } from "#/lib/state/location.ts";

type Props = { entry: Entry; to: Entry; mapping: OpenedMapping };

let { entry, to, mapping }: Props = $props();

const { line, mappings } = $derived(mapping);
const edit = $derived(mayCompose() && mappings.length === 1 ? mappings[0].edit : null);
</script>

{#snippet actions()}
  {#if edit}
    <Button
      {...composeLink(edit)}
      icon={Pencil}
      variant="primary"
    >
      Edit mapping
    </Button>
  {/if}
{/snippet}

<Inspector
  title="Mapping"
  back={withParams(page.url, { mapping: null })}
  rows={[]}
  index={-1}
  {edit}
  actions={edit ? actions : undefined}
>
  <MappingPanel
    {entry}
    {line}
    {to}
    {mappings}
    editable={mayCompose()}
  />
</Inspector>
