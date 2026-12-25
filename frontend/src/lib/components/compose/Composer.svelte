<script lang="ts">
import { resolve } from "$app/paths";
import { MappingEditor } from "@trakkin/mapping-editor";
import { AlertDialog, Button } from "@trakkin/svelte";
import { untrack } from "svelte";
import { getErrorMessage } from "#/lib/api/client.ts";
import { editMapping, getComposer, type Composer, type SessionAccount } from "#/lib/api/generated/client.ts";
import { composeSource, editorEntries } from "#/lib/components/compose/source.ts";
import { closeComposer, composing, finishComposing } from "#/lib/state/compose.ts";

type Props = { account: SessionAccount };

let { account }: Props = $props();

const query = $derived(composing());
const key = $derived(JSON.stringify(query));
let composer = $state<Composer>();
let open = $state(false);
let pending = $state(false);
let failure = $state("");
let unavailable = $state("");
const source = $derived(composer && composeSource(account.csrf, composer.context));
const draft = $derived(composer && { ...composer.draft, entries: editorEntries(composer.draft.entries) });
const title = $derived(composer?.context.draft || composer?.context.original ? "Edit mapping" : "New mapping");

$effect(() => {
  void key;
  const params = untrack(() => query);
  open = false;
  composer = undefined;
  failure = "";
  unavailable = "";
  if (!params) return;
  const controller = new AbortController();
  getComposer(params, { signal: controller.signal }).then(
    (result) => {
      composer = result;
      open = true;
    },
    (cause) => {
      if (!controller.signal.aborted) unavailable = getErrorMessage(cause);
    },
  );
  return () => controller.abort();
});

async function save(record: string | null) {
  if (!composer || pending) return;
  pending = true;
  failure = "";
  try {
    await editMapping({
      action: record === null ? "remove" : "save",
      csrf: account.csrf,
      context: composer.context,
      text: record ?? "",
    });
    open = false;
    await finishComposing();
  } catch (cause) {
    failure = getErrorMessage(cause);
  } finally {
    pending = false;
  }
}
</script>

{#if composer && source && draft}
  {const removable = $derived(!!composer.context.original)}
  <MappingEditor
    bind:open={
      () => open,
      (next) => {
        if (next) return;
        open = false;
        closeComposer();
      }
    }
    {title}
    base={resolve("")}
    {source}
    {draft}
    busy={pending}
    {failure}
  >
    {#snippet footer({ record, checking })}
      {#if removable}
        <Button
          variant="danger"
          disabled={pending}
          onclick={() => save(null)}
        >
          Remove mapping
        </Button>
      {/if}
      <Button
        variant="primary"
        disabled={!record || checking}
        loading={pending}
        onclick={() => save(record)}
      >
        Save to draft
      </Button>
    {/snippet}
  </MappingEditor>
{/if}

<AlertDialog.Root
  bind:open={
    () => !!unavailable,
    (next) => {
      if (!next) closeComposer();
    }
  }
>
  <AlertDialog.Content>
    {#snippet header()}
      <AlertDialog.Title class="text-heading font-semibold">Mapping unavailable</AlertDialog.Title>
    {/snippet}
    <AlertDialog.Description class="text-label text-text-secondary">{unavailable}</AlertDialog.Description>
    {#snippet footer()}
      <AlertDialog.Cancel>Close</AlertDialog.Cancel>
    {/snippet}
  </AlertDialog.Content>
</AlertDialog.Root>
