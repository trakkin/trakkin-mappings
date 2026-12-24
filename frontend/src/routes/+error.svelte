<script lang="ts">
import { resolve } from "$app/paths";
import { page } from "$app/state";
import CircleAlert from "@lucide/svelte/icons/circle-alert";
import LogIn from "@lucide/svelte/icons/log-in";
import { Button, EmptyState, PageTitle } from "@trakkin/svelte";
import { signInHref } from "#/lib/components/account/sign-in.ts";

const signIn = $derived(page.status === 401 && page.data.sign_in);
const title = $derived(
  signIn
    ? page.route.id?.startsWith("/changes")
      ? "Your draft and pull requests"
      : "Sign in to continue"
    : page.status === 404
      ? "Not found"
      : "Request failed",
);
</script>

<PageTitle {title} />
<EmptyState
  class="min-h-full"
  icon={signIn ? LogIn : CircleAlert}
  {title}
  description={signIn ? undefined : page.error?.message}
>
  {#snippet actions()}
    {#if signIn}
      <Button
        href={signInHref()}
        data-sveltekit-reload
        variant="primary"
      >
        Sign in with GitHub
      </Button>
    {/if}
    <Button href={resolve("")}>Explore</Button>
  {/snippet}
</EmptyState>
