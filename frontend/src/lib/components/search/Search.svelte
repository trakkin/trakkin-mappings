<script lang="ts">
import { goto } from "$app/navigation";
import { resolve } from "$app/paths";
import { page } from "$app/state";
import { Search } from "@lucide/svelte";
import { IconButton, TextInput } from "@trakkin/svelte";

let term = $derived(page.url.searchParams.get("q") ?? "");

function submit(event: SubmitEvent) {
  event.preventDefault();
  const url = new URL(resolve("/"), page.url);
  if (term) url.searchParams.set("q", term);
  void goto(url, { keepFocus: true });
}
</script>

<form
  role="search"
  aria-label="Mappings search"
  class="flex min-w-0 items-center gap-1.5"
  onsubmit={submit}
>
  <TextInput
    aria-label="Search mappings"
    placeholder="Reference or ID"
    autocomplete="off"
    bind:value={term}
  />
  <IconButton
    type="submit"
    icon={Search}
    label="Run search"
  />
</form>
