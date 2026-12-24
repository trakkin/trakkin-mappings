<script lang="ts">
import ArrowUpRight from "@lucide/svelte/icons/arrow-up-right";
import BookOpen from "@lucide/svelte/icons/book-open";
import Film from "@lucide/svelte/icons/film";
import Image from "@lucide/svelte/icons/image";
import { Chip, CopyButton, MediaArtwork } from "@trakkin/svelte";
import type { Entry } from "#/lib/api/generated/client.ts";

type Props = {
  media: Entry;
  detail?: string;
  additional?: number;
  expanded?: boolean;
  paired?: boolean;
};

let { media, detail, additional = 0, expanded = false, paired = false }: Props = $props();

const Icon = $derived(media.icon === "book" ? BookOpen : media.icon === "film" ? Film : Image);
const title = $derived(media.title || media.reference);
const titleClass = $derived(expanded ? "text-heading font-semibold wrap-anywhere" : "truncate font-medium");
const metadata = $derived([media.kind, media.year].filter(Boolean).join(" \u00b7 "));
const suffix = $derived(media.reference.lastIndexOf("/"));
</script>

{#snippet reference()}
  <code
    class="flex min-w-0 wrap-anywhere text-meta"
    title={media.reference}
  >
    {#if !expanded && suffix > 0}
      <span class="truncate">{media.reference.slice(0, suffix)}</span><span class="max-w-1/2 shrink-0 truncate">
        {media.reference.slice(suffix)}
      </span>
    {:else}
      {media.reference}
    {/if}
  </code>
{/snippet}

<div class={["@container/media flex min-w-0 flex-1 items-center", expanded ? "gap-3" : "gap-2"]}>
  <MediaArtwork
    frame={expanded ? "card" : "thumbnail"}
    images={media.image ? [{ src: media.image, fit: "cover" }] : []}
    class={["shrink-0", expanded ? "w-14 @md:w-16" : "w-(--thumbnail-width)"]}
  >
    {#snippet placeholder()}
      <Icon
        aria-hidden="true"
        size={expanded ? 22 : 16}
      />
    {/snippet}
  </MediaArtwork>
  <div class="min-w-0 flex-1">
    <div class="flex min-w-0 items-center gap-1.5">
      {#if media.title}
        {#if media.source_url}
          <a
            class={[titleClass, "relative z-1 hover:text-accent"]}
            target="_blank"
            rel="noopener noreferrer"
            href={media.source_url}
            {title}
          >
            {title}{#if expanded}<ArrowUpRight
                size={14}
                class="ml-1 inline text-text-muted"
                aria-hidden="true"
              />{/if}
          </a>
        {:else}
          <span
            class={titleClass}
            {title}
          >
            {title}
          </span>
        {/if}
      {/if}
      {#if detail}
        <span
          class="max-w-1/2 shrink-0 truncate text-meta text-accent"
          title={detail}
        >
          {detail}
        </span>
      {:else if paired && metadata}
        <span
          class="hidden max-w-1/3 shrink-0 truncate text-meta text-text-muted @xs/media:inline"
          title={metadata}
        >
          {metadata}
        </span>
      {/if}
      {#if additional}
        <Chip size="xs">+{additional}</Chip>
      {/if}
    </div>
    {#if expanded && metadata}
      <p class="mt-1 text-label text-text-secondary first-letter:uppercase">{metadata}</p>
    {/if}
    <div class="flex min-w-0 items-center gap-1 text-meta text-text-muted">
      {#if !media.title && media.source_url}
        <a
          class="relative z-1 min-w-0 hover:text-accent"
          href={media.source_url}
          target="_blank"
          rel="noopener noreferrer"
        >
          {@render reference()}
        </a>
      {:else}
        {@render reference()}
      {/if}
      <CopyButton
        iconOnly
        class={expanded
          ? undefined
          : "z-1 pointer-fine:opacity-0 pointer-fine:group-hover/result:opacity-100 pointer-fine:group-focus-within/result:opacity-100"}
        value={media.reference}
        label={`Copy reference: ${media.reference}`}
      />
    </div>
  </div>
</div>
