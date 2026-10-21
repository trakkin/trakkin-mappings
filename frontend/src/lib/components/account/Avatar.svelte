<script lang="ts">
import { MediaArtwork } from "@trakkin/svelte";
import type { ClassValue } from "svelte/elements";

type Props = { id: number; login: string; class?: ClassValue };

let { id, login, class: className }: Props = $props();
</script>

<MediaArtwork
  aria-hidden="true"
  frame="bleed"
  shape="square"
  images={[{ src: `https://avatars.githubusercontent.com/u/${id}?s=64`, fit: "cover" }]}
  class={["shrink-0 rounded-full", className]}
>
  {#snippet placeholder()}
    <span class="text-meta font-semibold text-text-secondary uppercase">{login.charAt(0)}</span>
  {/snippet}
</MediaArtwork>
