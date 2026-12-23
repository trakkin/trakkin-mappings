<script lang="ts">
import { resolve } from "$app/paths";
import { Button, Chip, SectionHeading } from "@trakkin/svelte";
import { preference } from "@trakkin/svelte/preferences";
import type { PatchPreview, Line } from "#/lib/api/generated/client.ts";

type Props = { patch: PatchPreview; href: string };

let { patch, href }: Props = $props();

const diffView = preference({
  storage: "sessionStorage",
  base: resolve("/"),
  name: "diff-view",
  valid: (value) => value === "unified" || value === "split",
});
let mode = $state<"unified" | "split">(diffView.read() ?? "unified");

function toggle() {
  mode = mode === "split" ? "unified" : "split";
  diffView.write(mode);
}

function pairs(group: Line[]) {
  const left = group.filter((line) => line.old !== null);
  const right = group.filter((line) => line.new !== null);
  return Array.from({ length: Math.max(left.length, right.length) }, (_, i) => [left[i], right[i]]);
}
</script>

<section
  class="space-y-2"
  id="files-changed"
>
  <div class="control-group flex-wrap">
    <SectionHeading>Files changed</SectionHeading>
    <Chip>{patch.diff.files.length}</Chip><span class="text-success">+{patch.diff.stats.additions}</span><span
      class="text-danger"
    >
      -{patch.diff.stats.deletions}
    </span>
    <Button
      class="ml-auto"
      size="sm"
      onclick={toggle}
    >
      {mode === "split" ? "Unified" : "Split"} view
    </Button>
  </div>
  <p class="text-meta text-text-muted wrap-anywhere">
    {patch.repository} &middot; {patch.base_branch} &middot; {patch.revision}
  </p>
  {#if patch.diff.files.length > 1}
    <nav
      class="flex flex-wrap gap-x-3 gap-y-1"
      aria-label="Changed files"
    >
      {#each patch.diff.files as file}
        <a
          href={"#diff-" + file.index}
          class="text-label text-text-muted wrap-anywhere hover:text-accent"
        >
          {file.path}
        </a>
      {/each}
    </nav>
  {/if}
  {#each patch.diff.files as file}
    <details
      open
      id={"diff-" + file.index}
      class="overflow-hidden rounded-panel border"
    >
      <summary class="cursor-pointer bg-surface-panel px-2.5 py-1.5 text-label wrap-anywhere">
        {file.path} &middot; {file.status} <span class="text-success">+{file.stats.additions}</span>
        <span class="text-danger">-{file.stats.deletions}</span>
      </summary>
      {#snippet line(row: Line | undefined, side?: "L" | "R")}
        {#if row}
          <div
            class={[
              "flex gap-2 px-2 font-mono text-label",
              row.old === null ? "bg-success/10" : row.new === null ? "bg-danger/10" : "",
            ]}
          >
            {#each ["L", "R"] as key}
              {#if !side || side === key}
                {const number = $derived(key === "L" ? row.old : row.new)}
                {const id = $derived("diff-" + file.index + "-" + key + number)}
                {#if number}
                  <a
                    class="min-w-8 shrink-0 text-right text-text-muted hover:text-accent"
                    {id}
                    href={"#" + id}
                  >
                    {number}
                  </a>
                {:else}
                  <span class="w-8 shrink-0"></span>
                {/if}
              {/if}
            {/each}
            <span>{row.old === null ? "+" : row.new === null ? "\u2212" : " "}</span><span
              class="wrap-anywhere whitespace-pre-wrap"
            >
              {#if row.highlight}{row.text.slice(0, row.highlight.start)}<mark class="bg-white/15 text-text-primary">
                  {row.text.slice(row.highlight.start, row.highlight.end)}
                </mark>{row.text.slice(row.highlight.end)}{:else}{row.text}{/if}
              {#if row.missing_newline}
                <span class="text-label text-text-muted"> (No newline)</span>
              {/if}
            </span>
          </div>
        {:else}
          <div></div>
        {/if}
      {/snippet}
      {#if file.hunks}
        <div class="overflow-auto">
          <div class={mode === "split" ? "min-w-[42rem]" : ""}>
            {#each file.hunks as hunk}
              <div class="bg-info/10 px-3 py-1 font-mono text-meta text-info">
                {hunk.header}
              </div>
              {#each hunk.groups as group}
                {#if mode === "unified"}
                  {#each group as row}{@render line(row)}{/each}
                {:else}
                  {#each pairs(group) as [left, right]}
                    <div class="grid grid-cols-2">
                      {@render line(left, "L")}{@render line(right, "R")}
                    </div>
                  {/each}
                {/if}
              {/each}
            {/each}
          </div>
        </div>
      {:else}
        <Button
          class="m-3"
          href={`${href}&file=${file.index}#diff-${file.index}`}
        >
          Load file diff
        </Button>
      {/if}
    </details>
  {/each}
</section>
