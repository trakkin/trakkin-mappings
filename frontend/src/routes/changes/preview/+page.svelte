<script lang="ts">
import { goto, refreshAll } from "$app/navigation";
import { resolve } from "$app/paths";
import ArrowLeft from "@lucide/svelte/icons/arrow-left";
import CircleCheck from "@lucide/svelte/icons/circle-check";
import FileWarning from "@lucide/svelte/icons/file-warning";
import {
  AlertDialog,
  Button,
  Checkbox,
  EmptyState,
  FilterSwitch,
  IconButton,
  Notice,
  PageToolbar,
} from "@trakkin/svelte";
import { countLabel } from "@trakkin/svelte/format";
import { preference } from "@trakkin/svelte/preferences";
import { getErrorMessage } from "#/lib/api/client.ts";
import { submitDraft } from "#/lib/api/generated/client.ts";
import Patch from "#/routes/changes/preview/Patch.svelte";
import type { PageProps as Props } from "./$types";

let { data }: Props = $props();

const layout = preference({
  storage: "localStorage",
  base: resolve(""),
  name: "patch",
  valid: (value) => value === "unified" || value === "split",
});
const draft = resolve("changes");
const { preview, failure } = $derived(data);
let split = $state(layout.read() === "split");
let accepted = $derived(!preview?.agreement);
let confirming = $state(false);
let published = $state("");
let pending = $state(false);
let rejected = $state("");

function arrange(value: boolean) {
  split = value;
  layout.write(value ? "split" : "unified");
}

async function submit(direct: boolean) {
  if (!data.account || !preview || pending) return;
  pending = true;
  rejected = "";
  try {
    await submitDraft({
      csrf: data.account.csrf,
      version: preview.version,
      preview: preview.token,
      accepted_agreement: preview.agreement?.url,
      direct,
    });
    if (direct) {
      published = preview.base_branch;
      confirming = false;
      await refreshAll();
    } else {
      await goto(resolve("changes/submitted"), { replace: true, refreshAll: true });
    }
  } catch (cause) {
    rejected = getErrorMessage(cause);
  } finally {
    pending = false;
  }
}
</script>

{#if published}
  <EmptyState
    fill
    icon={CircleCheck}
    title="Published to {published}"
    description="Explore shows your changes once the mappings are updated."
  >
    {#snippet actions()}
      <Button href={resolve("contribute")}>Review suggestions</Button>
      <Button href={resolve("")}>Explore</Button>
    {/snippet}
  </EmptyState>
{:else if preview}
  <PageToolbar label="Patch">
    <div class="flex flex-wrap items-center gap-2">
      <IconButton
        icon={ArrowLeft}
        label="Back to draft"
        href={draft}
      />
      <p class="min-w-0 grow text-label wrap-anywhere text-text-secondary">
        {countLabel(preview.changes, "change")} to {preview.repository}
        <span class="ml-1 text-success tabular-nums">+{preview.diff.stats.additions}</span>
        <span class="text-danger tabular-nums">&minus;{preview.diff.stats.deletions}</span>
      </p>
      <FilterSwitch
        label="Side by side"
        checked={split}
        onCheckedChange={arrange}
      />
    </div>
  </PageToolbar>
  {#if rejected && !confirming}<Notice banner>{rejected}</Notice>{/if}
  <div
    data-page-scroll
    class="page-gutter min-h-0 flex-1 space-y-3 overflow-auto py-(--section-gap)"
  >
    <Patch
      files={preview.diff.files}
      {split}
    />
  </div>
  <footer
    class="page-gutter flex shrink-0 flex-wrap items-center gap-2 border-t border-border-subtle py-(--toolbar-padding)"
  >
    <div class="min-w-0 flex-1 basis-80 space-y-1.5 text-label">
      {#if preview.agreement}
        <div class="flex items-center gap-2">
          <Checkbox
            bind:checked={accepted}
            aria-label={`I agree to the ${preview.agreement.title}`}
          />
          <p>
            I agree to the
            <a
              class="text-accent hover:underline"
              href={preview.agreement.url}
              target="_blank"
              rel="noopener noreferrer"
            >
              {preview.agreement.title}
            </a>
          </p>
        </div>
      {/if}
      <p class="wrap-anywhere text-text-muted">The commit will name {preview.author_email} as its author.</p>
    </div>
    <div class="control-group ml-auto flex-wrap">
      {#if data.account?.can_administer && !preview.updates}
        <Button
          disabled={pending || !accepted}
          onclick={() => (confirming = true)}
        >
          Publish directly
        </Button>
      {/if}
      <Button
        variant="primary"
        loading={pending && !confirming}
        disabled={!accepted}
        onclick={() => submit(false)}
      >
        {preview.updates ? `Update pull request #${preview.updates}` : "Open pull request"}
      </Button>
    </div>
  </footer>
  <AlertDialog.Root bind:open={confirming}>
    <AlertDialog.Confirm
      title="Publish directly?"
      confirmLabel="Publish to {preview.base_branch}"
      variant="primary"
      busy={pending}
      error={rejected}
      onconfirm={() => submit(true)}
    >
      This adds {countLabel(preview.changes, "change")} to <strong>{preview.base_branch}</strong> in
      <strong>{preview.repository}</strong> without a pull request.
    </AlertDialog.Confirm>
  </AlertDialog.Root>
{:else}
  <EmptyState
    fill
    icon={FileWarning}
    title="This draft can't be submitted yet"
    description={failure}
  >
    {#snippet actions()}
      <Button
        variant="primary"
        href={draft}
      >
        Back to draft
      </Button>
    {/snippet}
  </EmptyState>
{/if}
