<script lang="ts">
import "@fontsource-variable/geist/index.css";
import "@fontsource-variable/geist-mono/index.css";
import "$/app.css";
import AppShell from "$/lib/components/layout/AppShell.svelte";
import type { LayoutProps as Props } from "$/routes/$types";
import favicon from "@trakkin/brand/alternate/icon.svg";

let { children, data }: Props = $props();
</script>

<svelte:head>
  <link
    href={favicon}
    rel="icon"
    type="image/svg+xml"
  />
</svelte:head>

<AppShell session={data}>
  {@render children()}
</AppShell>
