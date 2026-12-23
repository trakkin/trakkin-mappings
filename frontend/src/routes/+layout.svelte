<script lang="ts">
import "@fontsource-variable/geist/index.css";
import "@fontsource-variable/geist-mono/index.css";
import "#/app.css";
import favicon from "@trakkin/brand/alternate/icon.svg";
import SignInPrompt from "#/lib/components/account/SignInPrompt.svelte";
import Composer from "#/lib/components/compose/Composer.svelte";
import AppShell from "#/lib/components/layout/AppShell.svelte";
import { closeComposer, composing } from "#/lib/state/compose.ts";
import type { LayoutProps as Props } from "./$types";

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
{#if data.account}
  <Composer account={data.account} />
{:else if data.sign_in && composing()}
  <SignInPrompt onclose={closeComposer} />
{/if}
