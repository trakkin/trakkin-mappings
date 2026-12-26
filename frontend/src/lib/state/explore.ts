import { resolve } from "$app/paths";
import { preference } from "@trakkin/svelte/preferences";

export const latestSearch = preference({
  storage: "sessionStorage",
  base: resolve(""),
  name: "explore",
  valid: (value): value is string => typeof value === "string" && value.startsWith("/"),
});
