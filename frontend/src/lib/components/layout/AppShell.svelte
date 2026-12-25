<script lang="ts">
import { afterNavigate, beforeNavigate, goto } from "$app/navigation";
import { resolve } from "$app/paths";
import { navigating, page } from "$app/state";
import Compass from "@lucide/svelte/icons/compass";
import Database from "@lucide/svelte/icons/database";
import GitCompareArrows from "@lucide/svelte/icons/git-compare-arrows";
import GitPullRequest from "@lucide/svelte/icons/git-pull-request";
import History from "@lucide/svelte/icons/history";
import LogIn from "@lucide/svelte/icons/log-in";
import Plus from "@lucide/svelte/icons/plus";
import Settings from "@lucide/svelte/icons/settings";
import icon from "@trakkin/brand/alternate/icon.svg";
import { Button, IconButton, WorkspaceShell } from "@trakkin/svelte";
import { joined } from "@trakkin/svelte/format";
import type { Snippet } from "svelte";
import type { Session } from "#/lib/api/generated/client.ts";
import { signInHref } from "#/lib/components/account/sign-in.ts";
import AccountControls from "#/lib/components/layout/AccountControls.svelte";
import SavedNotice from "#/lib/components/layout/SavedNotice.svelte";
import { composeLink } from "#/lib/state/compose.ts";
import { lists, resultsKey, scrollPosition } from "#/lib/state/scroll.ts";

type Props = { children: Snippet; session: Session };

let { children, session }: Props = $props();

let workspace = $state<HTMLElement>();
const root = resolve("");
const account = $derived(session.account);
const navigation = $derived([
  { label: "Explore", href: root, icon: Compass },
  ...(account || session.sign_in
    ? [
        { label: "Contribute", href: resolve("contribute"), icon: GitCompareArrows },
        { label: "Changes", href: resolve("changes"), icon: GitPullRequest, count: account?.draft },
      ]
    : []),
  { label: "Sources", href: resolve("sources"), icon: Database },
  { label: "Changelog", href: resolve("changelog"), icon: History },
  ...(account?.can_administer ? [{ label: "Administration", href: resolve("admin"), icon: Settings }] : []),
]);

const paged = $derived(page.route.id !== null && page.route.id in lists);

const current = $derived.by(() => {
  const route = page.route.id;
  if (route === "/entry") return root;
  if (route?.startsWith("/contribute/")) return resolve("contribute");
  if (route?.startsWith("/changes/")) return resolve("changes");
  return page.url.pathname;
});

function scrollContainer() {
  return workspace?.querySelector<HTMLElement>("[data-page-scroll]") ?? workspace;
}

beforeNavigate(({ from, shallow }) => {
  const container = scrollContainer();
  if (!shallow && from && container && !document.querySelector('[role="dialog"]'))
    scrollPosition(root, resultsKey(from)).write(container.scrollTop);
});

afterNavigate(({ from, shallow, to, type }) => {
  const container = scrollContainer();
  if (shallow || !container || !to || to.url.hash) return;
  const key = resultsKey(to);
  const restore = type === "enter" || type === "popstate" || (from && resultsKey(from) === key);
  container.scrollTop = restore ? (scrollPosition(root, key).read() ?? 0) : 0;
});
</script>

{#snippet accountControls(compact: boolean)}
  {#if account}
    {#if compact}
      <IconButton
        {...composeLink({})}
        variant="primary"
        icon={Plus}
        label="New mapping"
      />
    {:else}
      <Button
        {...composeLink({})}
        variant="primary"
        icon={Plus}
      >
        New mapping
      </Button>
    {/if}
    <AccountControls
      {account}
      {compact}
    />
  {:else if session.sign_in}
    <Button
      href={signInHref()}
      data-sveltekit-reload
      icon={LogIn}
    >
      {compact ? "Sign in" : "Sign in with GitHub"}
    </Button>
  {:else}
    <span class="text-meta text-text-muted">Read only</span>
  {/if}
{/snippet}

<WorkspaceShell
  brand={{ icon, name: "Trakkin", section: "Mappings", href: root, detail: session.runner, loading: !!navigating.to }}
  formatTitle={(title) => joined(session.runner, title, "Trakkin Mappings")}
  {navigation}
  {current}
  onnavigate={(href) => void goto(href)}
  scrollable={!paged || !!page.error}
  bind:workspace
>
  {#snippet sidebarFooter()}
    <div class="flex flex-col">{@render accountControls(false)}</div>
  {/snippet}
  {#snippet mobileActions()}
    {@render accountControls(true)}
  {/snippet}
  {@render children()}
</WorkspaceShell>
{#if page.state.saved && page.route.id !== "/changes/(draft)"}
  <SavedNotice />
{/if}
