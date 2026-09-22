<script lang="ts">
import { resolve } from "$app/paths";
import { page } from "$app/state";
import { CircleAlert } from "@lucide/svelte";
import { Button, EmptyState, PageTitle } from "@trakkin/svelte";

const title = $derived(page.status === 404 ? "Not found" : "Request failed");
</script>

<PageTitle {title} />
<EmptyState
  class="min-h-full"
  icon={CircleAlert}
  {title}
  description={page.error?.message}
>
  {#snippet actions()}
    <Button href={resolve("/")}>Explore</Button>
  {/snippet}
</EmptyState>
