<script lang="ts">
import { resultsKey, scrollPosition } from "$/lib/state/scroll";
import { afterNavigate, beforeNavigate, goto } from "$app/navigation";
import { resolve } from "$app/paths";
import { navigating, page } from "$app/state";
import { Compass, Database } from "@lucide/svelte";
import icon from "@trakkin/brand/alternate/icon.svg";
import { WorkspaceShell } from "@trakkin/svelte";
import type { Snippet } from "svelte";

type Props = { children: Snippet };

let { children }: Props = $props();

let workspace = $state<HTMLElement>();
const root = resolve("/");
const navigation = [
  { label: "Explore", href: root, icon: Compass },
  { label: "Sources", href: resolve("/sources"), icon: Database },
];

const paged = $derived(page.route.id === "/" || page.route.id === "/entity" || page.route.id === "/mapping/[id]");

const current = $derived.by(() => {
  const route = page.route.id;
  if (route === "/mapping/[id]" || route === "/entity") return root;
  return page.url.pathname;
});

function scrollContainer() {
  return workspace?.querySelector<HTMLElement>("[data-page-scroll]") ?? workspace;
}

beforeNavigate(({ from }) => {
  const container = scrollContainer();
  if (from && container && !document.querySelector('[role="dialog"]'))
    scrollPosition(root, resultsKey(from)).write(container.scrollTop);
});

afterNavigate(({ from, to, type }) => {
  const container = scrollContainer();
  if (!container || !to || to.url.hash) return;
  const key = resultsKey(to);
  const restore = type === "enter" || type === "popstate" || (from && resultsKey(from) === key);
  container.scrollTop = restore ? (scrollPosition(root, key).read() ?? 0) : 0;
});
</script>

<WorkspaceShell
  brand={{ icon, name: "Trakkin", section: "Mappings", href: root, loading: !!navigating.to }}
  formatTitle={(title) => [title, "Trakkin Mappings"].filter(Boolean).join(" \u00b7 ")}
  {navigation}
  {current}
  onnavigate={(href) => void goto(href)}
  scrollable={!paged || !!page.error}
  bind:workspace
>
  {#snippet sidebarFooter()}
    <span class="text-meta text-text-muted">Read only</span>
  {/snippet}
  {@render children()}
</WorkspaceShell>
