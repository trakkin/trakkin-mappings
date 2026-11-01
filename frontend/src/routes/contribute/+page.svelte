<script lang="ts">
import { getErrorMessage } from "$/lib/api/client";
import { decideSuggestion, type SuggestionAction } from "$/lib/api/generated/client";
import SignInPrompt from "$/lib/components/account/SignInPrompt.svelte";
import Correspondence from "$/lib/components/catalog/Correspondence.svelte";
import Inspector from "$/lib/components/catalog/Inspector.svelte";
import Related from "$/lib/components/catalog/Related.svelte";
import Results from "$/lib/components/catalog/Results.svelte";
import { composeLink } from "$/lib/state/compose";
import type { PageProps as Props } from "$/routes/contribute/$types";
import { goto } from "$app/navigation";
import { GitCompareArrows, ListChecks, Pencil, Unlink } from "@lucide/svelte";
import { Button, IconButton, Notice, PageFrame, SectionHeading } from "@trakkin/svelte";

let { data }: Props = $props();

const queue = $derived(data.queue);
const index = $derived(queue.rows.findIndex((row) => row.key === queue.selected));
let pending = $state(false);
let failure = $state("");
let prompting = $state(false);

$effect(() => {
  void queue;
  failure = "";
});

async function decide(action: SuggestionAction) {
  if (!data.account) {
    prompting = true;
    return;
  }
  if (pending) return;
  const current = queue;
  pending = true;
  failure = "";
  try {
    await decideSuggestion({
      action,
      csrf: data.account.csrf,
      proposal: queue.selected,
      version: queue.draft_version,
    });
    if (queue !== current) return;
    await goto(current.skip ?? current.back, { replaceState: true, invalidateAll: true });
  } catch (e) {
    if (queue === current) failure = getErrorMessage(e);
  } finally {
    pending = false;
  }
}
</script>

<PageFrame title="Contribute">
  {#if index < 0}
    {#each queue.statuses as status}
      <Notice
        banner
        tone="warning">{status}</Notice
      >
    {/each}
  {/if}
  <Results
    rows={queue.rows}
    selected={queue.selected}
    back={queue.back}
    next={queue.next}
    empty="No pending suggestions"
  />
</PageFrame>

{#if index >= 0}
  {#key queue}
    <Inspector
      title="Review suggestion"
      back={queue.back}
      rows={queue.rows}
      {index}
      previous={queue.previous}
      next={queue.skip}
      edit={queue.edit}
    >
      {#if queue.view}
        {#if !queue.acceptable}
          <Notice tone="warning">
            This suggestion is out of date. You can dismiss it or wait for the next refresh.
          </Notice>
        {/if}
        <Correspondence
          view={queue.view}
          preview={queue.preview}
        >
          {#if queue.statuses.length || queue.evidence.length}
            <section class="space-y-2">
              <SectionHeading
                level={3}
                icon={ListChecks}>Match evidence</SectionHeading
              >
              <p class="text-label wrap-anywhere text-text-secondary">{queue.statuses.join(" \u00b7 ")}</p>
              {#each queue.evidence as rule}<pre class="code-block text-label">{rule}</pre>{/each}
            </section>
          {/if}
        </Correspondence>
        {#if queue.preview?.mappings.length}
          <Related
            title="Existing mappings"
            icon={GitCompareArrows}
            rows={queue.preview.mappings}
          />
        {/if}
      {/if}
      {#snippet actions()}
        {#if failure}
          <Notice>{failure}</Notice>
        {/if}
        {#if data.account || data.sign_in}
          {#if queue.edit}
            <div class="control-group mr-auto">
              <IconButton
                icon={Pencil}
                label="Edit mapping"
                title="Edit mapping (e)"
                aria-keyshortcuts="e"
                {...composeLink(queue.edit)}
              />
              {#if queue.negative}
                <IconButton
                  icon={Unlink}
                  label="Create negative assertion"
                  title="Draft a negative assertion for this match"
                  {...composeLink(queue.negative)}
                />
              {/if}
            </div>
          {/if}
          <div class="control-group">
            <Button
              disabled={pending}
              onclick={() => decide("dismiss")}>Dismiss</Button
            >
            {#if queue.acceptable}
              <Button
                variant="primary"
                aria-label={queue.skip ? "Accept & next" : "Accept"}
                disabled={pending}
                onclick={() => decide("accept")}>Accept</Button
              >
            {/if}
          </div>
        {/if}
      {/snippet}
    </Inspector>
  {/key}
{/if}

{#if prompting}
  <SignInPrompt onclose={() => (prompting = false)} />
{/if}
