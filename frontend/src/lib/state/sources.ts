import { page } from "$app/state";

export function sourceName(namespace: string) {
  return page.data.sources[namespace]?.name ?? namespace;
}

export function sourceIcon(namespace: string) {
  return page.data.sources[namespace]?.icon_url;
}

export function sourceItems() {
  return Object.entries(page.data.sources).map(([value, { name }]) => ({ value, label: name }));
}
