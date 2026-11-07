<script lang="ts">
import type { LayoutProps as Props } from "$/routes/changes/$types";
import { resolve } from "$app/paths";
import { page } from "$app/state";
import { PageFrame, Tabs } from "@trakkin/svelte";

let { children }: Props = $props();

const submitted = resolve("/changes?submitted=true");
const items = [
  { label: "Draft", href: resolve("/changes") },
  { label: "Submitted", href: submitted },
];
</script>

<PageFrame title="Changes">
  <Tabs.Navigation
    label="Changes"
    {items}
    current={page.url.searchParams.get("submitted") === "true" ? submitted : page.url.pathname}
  />
  {@render children()}
</PageFrame>
