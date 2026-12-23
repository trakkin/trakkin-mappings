<script lang="ts">
import { AlertDialog } from "@trakkin/svelte";
import { signInHref } from "#/lib/components/account/sign-in.ts";

type Props = { onclose: () => void };

let { onclose }: Props = $props();
</script>

<AlertDialog.Root
  open
  onOpenChange={(open) => {
    if (!open) onclose();
  }}
>
  <AlertDialog.Confirm
    title="Sign in to contribute"
    confirmLabel="Sign in with GitHub"
    variant="primary"
    busy={false}
    onconfirm={() => location.assign(signInHref())}
  >
    You'll come back to this page after signing in.
  </AlertDialog.Confirm>
</AlertDialog.Root>
