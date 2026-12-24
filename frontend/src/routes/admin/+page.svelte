<script lang="ts">
import { afterNavigate, goto } from "$app/navigation";
import { resolve } from "$app/paths";
import { navigating } from "$app/state";
import GitBranch from "@lucide/svelte/icons/git-branch";
import Users from "@lucide/svelte/icons/users";
import { Chip, PageFrame, Pagination, SectionHeading, Table, TextInput } from "@trakkin/svelte";
import Avatar from "#/lib/components/account/Avatar.svelte";
import Maintenance from "#/routes/admin/Maintenance.svelte";
import type { PageProps as Props } from "./$types";

let { data }: Props = $props();

let search = $state("");
const query = $derived(search.trim());

afterNavigate(({ type }) => {
  if (type !== "goto") search = data.search;
});

$effect(() => {
  if (query === data.search) return;
  const timer = setTimeout(() => showAccounts(0, true), query ? 200 : 0);
  return () => clearTimeout(timer);
});

function showAccounts(pageIndex: number, searching = false) {
  const params = new URLSearchParams();
  if (query) params.set("q", query);
  if (pageIndex) params.set("accounts", String(pageIndex + 1));
  const url = resolve("admin") + (params.size ? `?${params}` : "") + "#accounts";
  void goto(url, { reset: false, replace: searching }).then(() => {
    if (!searching) document.getElementById("accounts")?.scrollIntoView();
  });
}
</script>

<PageFrame title="Administration">
  {#if data.maintenance && data.account}<Maintenance csrf={data.account.csrf} />{/if}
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
          bind:value={search}
        />
      </div>
      <Pagination
        label="Accounts"
        pageIndex={data.pageIndex}
        hasNext={data.has_more}
        loading={!!navigating.to || query !== data.search}
        onprevious={() => showAccounts(data.pageIndex - 1)}
        onnext={() => showAccounts(data.pageIndex + 1)}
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
      {#each data.accounts as { role, account } (account.id)}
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
          <td class="text-meta text-text-muted">{account.signed_in}</td>
          <td class="text-meta text-text-muted">{account.role_checked}</td>
        </tr>
      {:else}
        <tr>
          <td
            colspan="6"
            class="text-center text-text-muted"
          >
            {data.search ? "No matching accounts." : "No accounts on this page."}
          </td>
        </tr>
      {/each}
    </Table>
    <p class="text-meta text-text-muted">Most recent sign-ins first. Times are UTC.</p>
  </section>
  <section class="page-gutter space-y-2 py-(--section-gap)">
    <SectionHeading icon={GitBranch}>Publication</SectionHeading>
    <div class="flex flex-wrap items-center gap-3">
      <Chip
        status
        tone={data.publishing ? "success" : "warning"}
      >
        {data.publishing ? "Enabled" : "Disabled"}
      </Chip>
      <a
        class="min-w-0 wrap-anywhere text-accent hover:underline"
        href={`https://github.com/${data.repository}`}
        rel="noopener noreferrer"
        target="_blank"
      >
        {data.repository}
      </a>
    </div>
    <p class="wrap-anywhere text-label text-text-muted">
      {#if data.publishing}
        Contributions open pull requests in this repository.
      {:else}
        {data.corpus ? `The index follows ${data.corpus}.` : "No corpus is indexed."} Index this repository to publish contributions.
      {/if}
    </p>
  </section>
</PageFrame>
