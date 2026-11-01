<script lang="ts">
import "@fontsource-variable/geist/index.css";
import "@fontsource-variable/geist-mono/index.css";
import "$/app.css";
import SignInPrompt from "$/lib/components/account/SignInPrompt.svelte";
import Composer from "$/lib/components/compose/Composer.svelte";
import AppShell from "$/lib/components/layout/AppShell.svelte";
import { closeComposer, composing } from "$/lib/state/compose";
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
{#if data.account}
  <Composer account={data.account} />
{:else if data.sign_in && composing()}
  <SignInPrompt onclose={closeComposer} />
{/if}
