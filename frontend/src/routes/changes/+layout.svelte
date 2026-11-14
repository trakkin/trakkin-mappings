<script lang="ts">
import type { LayoutProps as Props } from "$/routes/changes/$types";
import { resolve } from "$app/paths";
import { page } from "$app/state";
import { PageFrame, Tabs } from "@trakkin/svelte";

let { children, data }: Props = $props();

const submitted = resolve("/changes?submitted=true");
const items = $derived.by(() => {
  const links = [
    { label: "Draft", href: resolve("/changes") },
    { label: "Submitted", href: submitted },
  ];
  if (data.account?.can_review) links.push({ label: "Review", href: resolve("/changes/review") });
  return links;
});
</script>

<PageFrame title="Changes">
  <Tabs.Navigation
    label="Changes"
    {items}
    current={page.url.searchParams.get("submitted") === "true" ? submitted : page.url.pathname}
  />
  {@render children()}
</PageFrame>
