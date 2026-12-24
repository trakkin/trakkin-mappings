import type { ReadonlyURL } from "$app/state";

export function withParams(url: ReadonlyURL, changes: Record<string, string | null | undefined>) {
  const query = new URLSearchParams(url.search);
  for (const [name, value] of Object.entries(changes)) {
    if (value) query.set(name, value);
    else query.delete(name);
  }
  return url.pathname + (query.size ? `?${query}` : "");
}
