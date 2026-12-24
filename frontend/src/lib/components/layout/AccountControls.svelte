<script lang="ts">
import { resolve } from "$app/paths";
import ExternalLink from "@lucide/svelte/icons/external-link";
import { AccountMenu, DropdownMenu } from "@trakkin/svelte";
import type { SessionAccount } from "#/lib/api/generated/client.ts";
import Avatar from "#/lib/components/account/Avatar.svelte";

type Props = { account: SessionAccount; compact: boolean };

let { account, compact }: Props = $props();

let form: HTMLFormElement;
</script>

<form
  bind:this={form}
  action={resolve("/") + "logout"}
  method="post"
  class={compact ? "shrink-0" : "mt-3 border-t border-border-subtle pt-3"}
>
  <input
    type="hidden"
    name="csrf"
    value={account.csrf}
  />
  <AccountMenu
    name={account.login}
    {compact}
    onsignout={() => form.requestSubmit()}
  >
    {#snippet avatar()}
      <Avatar
        id={account.id}
        login={account.login}
        class="size-5"
      />
    {/snippet}
    <DropdownMenu.Item>
      {#snippet child({ props })}
        <a
          {...props}
          href={`https://github.com/${encodeURIComponent(account.login)}`}
          target="_blank"
          rel="noopener noreferrer"
        >
          <ExternalLink
            size={14}
            aria-hidden="true"
          />
          <span class="truncate">{compact ? account.login : "GitHub profile"}</span>
        </a>
      {/snippet}
    </DropdownMenu.Item>
  </AccountMenu>
</form>
