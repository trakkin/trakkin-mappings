<script lang="ts">
import { resolve } from "$app/paths";
import { page } from "$app/state";
import { PageFrame, Tabs } from "@trakkin/svelte";
import type { LayoutProps as Props } from "./$types";

let { children, data }: Props = $props();

const draft = resolve("changes");
const items = $derived([
  { label: "Draft", href: draft },
  { label: "Submitted", href: resolve("changes/submitted") },
  ...(data.account?.can_review ? [{ label: "Review", href: resolve("changes/review") }] : []),
]);
</script>

<PageFrame title="Changes">
  <Tabs.Navigation
    label="Changes"
    {items}
    current={page.route.id === "/changes/preview" ? draft : page.url.pathname}
  />
  {@render children()}
</PageFrame>
