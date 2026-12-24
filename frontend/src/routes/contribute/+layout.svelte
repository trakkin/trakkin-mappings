<script lang="ts">
import { resolve } from "$app/paths";
import { page } from "$app/state";
import { PageFrame, Tabs } from "@trakkin/svelte";
import type { LayoutProps as Props } from "./$types";

let { children }: Props = $props();
</script>

<PageFrame title="Contribute">
  <Tabs.Navigation
    label="Contribute"
    current={page.url.pathname}
    items={[
      { label: "Suggestions", href: resolve("contribute") },
      { label: "Partly mapped", href: resolve("contribute/partly-mapped") },
      { label: "Not mapped", href: resolve("contribute/not-mapped") },
    ]}
  />
  {@render children()}
</PageFrame>
