<script lang="ts">
import BookOpen from "@lucide/svelte/icons/book-open";
import Film from "@lucide/svelte/icons/film";
import Image from "@lucide/svelte/icons/image";
import { MediaArtwork } from "@trakkin/svelte";
import type { ComponentProps } from "svelte";
import type { Entry } from "#/lib/api/generated/client.ts";

type Props = Pick<ComponentProps<typeof MediaArtwork>, "class" | "frame"> & { entry: Entry; width?: string };

let { entry, frame = "thumbnail", width = "w-(--thumbnail-width)", class: className }: Props = $props();

const Icon = $derived(entry.icon === "book" ? BookOpen : entry.icon === "film" ? Film : Image);
</script>

<MediaArtwork
  {frame}
  images={entry.image ? [{ src: entry.image, fit: "cover" }] : []}
  class={["shrink-0", width, className]}
>
  {#snippet placeholder()}
    <Icon
      aria-hidden="true"
      size={frame === "card" ? 22 : 14}
    />
  {/snippet}
</MediaArtwork>
