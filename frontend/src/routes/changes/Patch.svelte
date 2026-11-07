<script lang="ts">
import type { PatchPreview } from "$/lib/api/generated/client";
import { Chip, SectionHeading } from "@trakkin/svelte";

type Props = { patch: PatchPreview };

let { patch }: Props = $props();
</script>

<section
  class="space-y-2"
  id="files-changed"
>
  <div class="control-group flex-wrap">
    <SectionHeading>Files changed</SectionHeading>
    <Chip>{patch.diff.files.length}</Chip><span class="text-success">+{patch.diff.stats.additions}</span><span
      class="text-danger">-{patch.diff.stats.deletions}</span
    >
  </div>
  <p class="text-meta text-text-muted wrap-anywhere">
    {patch.repository} &middot; {patch.base_branch} &middot; {patch.revision}
  </p>
  {#if patch.diff.files.length > 1}
    <nav
      class="flex flex-wrap gap-x-3 gap-y-1"
      aria-label="Changed files"
    >
      {#each patch.diff.files as file, index}
        <a
          href={"#diff-" + index}
          class="text-label text-text-muted wrap-anywhere hover:text-accent">{file.path}</a
        >
      {/each}
    </nav>
  {/if}
  {#each patch.diff.files as file, index}
    <details
      open
      id={"diff-" + index}
      class="overflow-hidden rounded-panel border"
    >
      <summary class="cursor-pointer bg-surface-panel px-2.5 py-1.5 text-label wrap-anywhere"
        >{file.path} &middot; {file.status} <span class="text-success">+{file.stats.additions}</span>
        <span class="text-danger">-{file.stats.deletions}</span></summary
      >
      <div class="overflow-auto">
        {#each file.hunks as hunk}
          <div class="bg-info/10 px-3 py-1 font-mono text-meta text-info">
            {hunk.header}
          </div>
          {#each hunk.lines as row}
            <div
              class={[
                "flex gap-2 px-2 font-mono text-label",
                row.old === null ? "bg-success/10" : row.new === null ? "bg-danger/10" : "",
              ]}
            >
              {#each ["L", "R"] as key}
                {@const number = key === "L" ? row.old : row.new}
                {@const id = "diff-" + index + "-" + key + number}
                {#if number}
                  <a
                    class="min-w-8 shrink-0 text-right text-text-muted hover:text-accent"
                    {id}
                    href={"#" + id}>{number}</a
                  >
                {:else}
                  <span class="w-8 shrink-0"></span>
                {/if}
              {/each}
              <span>{row.old === null ? "+" : row.new === null ? "\u2212" : " "}</span><span
                class="wrap-anywhere whitespace-pre-wrap"
              >
                {row.text}
                {#if row.missing_newline}
                  <span class="text-label text-text-muted"> (No newline)</span>
                {/if}</span
              >
            </div>
          {/each}
        {/each}
      </div>
    </details>
  {/each}
</section>
