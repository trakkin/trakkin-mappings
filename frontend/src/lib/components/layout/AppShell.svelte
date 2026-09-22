<script lang="ts">
import { resultsKey, scrollPosition } from "$/lib/state/scroll";
import { afterNavigate, beforeNavigate, goto } from "$app/navigation";
import { resolve } from "$app/paths";
import { navigating, page } from "$app/state";
import { Compass } from "@lucide/svelte";
import icon from "@trakkin/brand/alternate/icon.svg";
import { WorkspaceShell } from "@trakkin/svelte";
import type { Snippet } from "svelte";

type Props = { children: Snippet };

let { children }: Props = $props();

let workspace = $state<HTMLElement>();
const root = resolve("/");
const navigation = [{ label: "Explore", href: root, icon: Compass }];

function scrollContainer() {
  return workspace?.querySelector<HTMLElement>("[data-page-scroll]") ?? workspace;
}

beforeNavigate(({ from }) => {
  const container = scrollContainer();
  if (from && container && !document.querySelector('[role="dialog"]'))
    scrollPosition(root, resultsKey(from.url)).write(container.scrollTop);
});

afterNavigate(({ from, to, type }) => {
  const container = scrollContainer();
  if (!container || !to || to.url.hash) return;
  const key = resultsKey(to.url);
  const restore = type === "enter" || type === "popstate" || (from && resultsKey(from.url) === key);
  container.scrollTop = restore ? (scrollPosition(root, key).read() ?? 0) : 0;
});
</script>

<WorkspaceShell
  brand={{ icon, name: "Trakkin", section: "Mappings", href: root, loading: !!navigating.to }}
  formatTitle={(title) => [title, "Trakkin Mappings"].filter(Boolean).join(" \u00b7 ")}
  {navigation}
  current={root}
  onnavigate={(href) => void goto(href)}
  scrollable={!!page.error}
  bind:workspace
>
  {#snippet sidebarFooter()}
    <span class="text-meta text-text-muted">Read only</span>
  {/snippet}
  {@render children()}
</WorkspaceShell>
