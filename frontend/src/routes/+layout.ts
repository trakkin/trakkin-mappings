import { getSession } from "$/lib/api/generated/client";
import type { LayoutLoad } from "$/routes/$types";

export const ssr = false;
export const load: LayoutLoad = ({ fetch }) => getSession({ fetch });
