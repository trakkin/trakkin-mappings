<script lang="ts">
import { resolve } from "$app/paths";
import CircleCheck from "@lucide/svelte/icons/circle-check";
import { fly } from "svelte/transition";
</script>

<p
  role="status"
  class="fixed inset-x-0 bottom-18 z-40 mx-auto flex w-fit items-center gap-2 rounded-panel border border-border-strong bg-surface-overlay px-3.5 py-2.5 text-label shadow-[0_8px_28px_rgb(0_0_0/40%)]"
  transition:fly={{ y: 12, duration: 180 }}
>
  <CircleCheck
    size={15}
    class="text-success"
    aria-hidden="true"
  />
  Saved to your draft
  <a
    href={resolve("changes")}
    class="ml-1 font-medium text-accent hover:underline"
  >
    View draft
  </a>
</p>
