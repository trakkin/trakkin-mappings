<script lang="ts">
import FileCode from "@lucide/svelte/icons/file-code";
import { CopyButton, SectionHeading } from "@trakkin/svelte";

type Props = { title: string; text: string; provenance?: string };

let { title, text, provenance }: Props = $props();
</script>

<section class="space-y-2">
  <div class="control-group">
    <SectionHeading
      class="grow"
      level={3}
      icon={FileCode}
    >
      {title}
    </SectionHeading>
    <CopyButton
      value={text}
      label="Copy record"
    />
  </div>
  <pre class="code-block text-label">{text}</pre>
  {#if provenance}
    <p class="text-meta wrap-anywhere text-text-muted">{provenance}</p>
  {/if}
</section>
