<script lang="ts">
import { afterNavigate, goto } from "$app/navigation";
import { resolve } from "$app/paths";
import { navigating } from "$app/state";
import Users from "@lucide/svelte/icons/users";
import { Pagination, SectionHeading, Table, TextInput } from "@trakkin/svelte";
import { formatTimestamp } from "@trakkin/svelte/format";
import type { Listed } from "#/lib/api/generated/client.ts";
import Avatar from "#/lib/components/account/Avatar.svelte";

type Props = { accounts: Listed[]; hasNext: boolean; pageIndex: number; search: string };

let { accounts, hasNext, pageIndex, search }: Props = $props();

let typed = $state("");
const query = $derived(typed.trim());

afterNavigate(({ type }) => {
  if (type !== "goto") typed = search;
});

$effect(() => {
  if (query === search) return;
  const timer = setTimeout(() => show(0, true), query ? 200 : 0);
  return () => clearTimeout(timer);
});

function show(pageIndex: number, searching = false) {
  const params = new URLSearchParams();
  if (query) params.set("q", query);
  if (pageIndex) params.set("accounts", String(pageIndex + 1));
  const url = resolve("admin") + (params.size ? `?${params}` : "") + "#accounts";
  void goto(url, { reset: false, replace: searching }).then(() => {
    if (!searching) document.getElementById("accounts")?.scrollIntoView();
  });
}
</script>

<section
  id="accounts"
  class="page-gutter @container space-y-3 border-b border-border-subtle py-(--section-gap)"
>
  <div class="flex flex-wrap items-center gap-3">
    <SectionHeading
      class="grow"
      icon={Users}
    >
      Accounts
    </SectionHeading>
    <div class="w-56 @max-lg:order-last @max-lg:w-full">
      <TextInput
        type="search"
        controlSize="sm"
        aria-label="Search accounts"
        placeholder="Search by username or ID"
        autocomplete="off"
        bind:value={typed}
      />
    </div>
    <Pagination
      label="Accounts"
      {pageIndex}
      {hasNext}
      loading={!!navigating.to || query !== search}
      onprevious={() => show(pageIndex - 1)}
      onnext={() => show(pageIndex + 1)}
    />
  </div>
  <Table label="Accounts">
    {#snippet headings()}
      <th>Account</th>
      <th>GitHub ID</th>
      <th>Role</th>
      <th>Sessions</th>
      <th>Last sign-in</th>
      <th>Role checked</th>
    {/snippet}
    {#each accounts as { role, account } (account.id)}
      <tr>
        <td>
          <a
            href={`https://github.com/${encodeURIComponent(account.login)}`}
            rel="noopener noreferrer"
            target="_blank"
            class="flex w-fit items-center gap-2 font-medium hover:text-accent"
          >
            <Avatar
              id={account.id}
              login={account.login}
              class="size-6"
            />
            {account.login}
          </a>
        </td>
        <td class="text-text-muted tabular-nums">{account.id}</td>
        <td>
          {role}
          {#if role !== account.role}<span class="text-text-muted">({account.role} on GitHub)</span>{/if}
        </td>
        <td class="tabular-nums">{account.sessions}</td>
        <td class="text-text-muted">{formatTimestamp(account.signed_in_at)}</td>
        <td class="text-text-muted">{formatTimestamp(account.role_checked_at)}</td>
      </tr>
    {:else}
      <tr>
        <td
          colspan="6"
          class="text-center text-text-muted"
        >
          {search ? "No matching accounts." : "No accounts on this page."}
        </td>
      </tr>
    {/each}
  </Table>
</section>
