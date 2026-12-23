import { getSession } from "#/lib/api/generated/client.ts";
import type { LayoutLoad } from "./$types";

export const ssr = false;
export const load: LayoutLoad = ({ fetch }) => getSession({ fetch });
