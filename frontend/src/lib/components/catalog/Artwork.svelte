<script lang="ts">
import BookOpen from "@lucide/svelte/icons/book-open";
import Film from "@lucide/svelte/icons/film";
import Image from "@lucide/svelte/icons/image";
import { MediaArtwork } from "@trakkin/svelte";
import type { ComponentProps } from "svelte";
import type { Entry } from "#/lib/api/generated/client.ts";

type Props = { entry: Entry; expanded?: boolean; class?: ComponentProps<typeof MediaArtwork>["class"] };

let { entry, expanded = false, class: className }: Props = $props();

const Icon = $derived(entry.icon === "book" ? BookOpen : entry.icon === "film" ? Film : Image);
</script>

<MediaArtwork
  frame={expanded ? "card" : "thumbnail"}
  images={entry.image ? [{ src: entry.image, fit: "cover" }] : []}
  class={["shrink-0", expanded ? "w-14 @md:w-16" : "w-(--thumbnail-width)", className]}
>
  {#snippet placeholder()}
    <Icon
      aria-hidden="true"
      size={expanded ? 22 : 16}
    />
  {/snippet}
</MediaArtwork>
