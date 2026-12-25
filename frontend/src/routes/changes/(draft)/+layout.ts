import { getDraft } from "#/lib/api/generated/client.ts";
import type { LayoutLoad } from "./$types";

export const load: LayoutLoad = async ({ fetch }) => ({ draft: await getDraft({ fetch }) });
