<script lang="ts">
import Submissions from "#/routes/changes/Submissions.svelte";
import type { PageProps as Props } from "./$types";

let { data }: Props = $props();
</script>

<Submissions
  {...data}
  review
/>
