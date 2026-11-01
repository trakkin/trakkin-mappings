<script lang="ts">
import Explore from "$/lib/components/catalog/Explore.svelte";
import type { PageProps as Props } from "$/routes/entity/$types";

let { data }: Props = $props();
</script>

<Explore
  view={data.explore}
  session={data}
/>
