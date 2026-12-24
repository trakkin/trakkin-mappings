import { resolve } from "$app/paths";
import { preference } from "@trakkin/svelte/preferences";

/** The latest search on Explore, for the way back from an opened entry. */
export const latestSearch = preference({
  storage: "sessionStorage",
  base: resolve(""),
  name: "explore",
  valid: (value): value is string => typeof value === "string" && value.startsWith("/"),
});
