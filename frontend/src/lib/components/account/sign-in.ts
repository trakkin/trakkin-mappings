import { resolve } from "$app/paths";
import { page } from "$app/state";

export function signInHref() {
  const root = resolve("/");
  const next = "/" + page.url.pathname.slice(root.length) + page.url.search;
  return `${root}login?${new URLSearchParams({ next })}`;
}
