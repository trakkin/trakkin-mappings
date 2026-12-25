import { goto } from "$app/navigation";
import { page } from "$app/state";
import type { GetComposerParams } from "#/lib/api/generated/client.ts";

const keys = ["create", "edit", "draft", "left", "right", "suggestion", "negative"] as const;

function composeUrl(query: GetComposerParams | null) {
  const url = new URL(page.url.href);
  for (const key of keys) url.searchParams.delete(key);
  const entries = Object.entries(query ?? {}).filter(([, value]) => value !== undefined);
  if (query && !entries.length) url.searchParams.set("create", "1");
  for (const [key, value] of entries) url.searchParams.set(key, String(value));
  return url;
}

export function composing(): GetComposerParams | null {
  if (page.state.compose) return page.state.compose;
  const { searchParams } = page.url;
  if (!keys.some((key) => searchParams.has(key))) return null;
  const read = (key: (typeof keys)[number]) => searchParams.get(key) ?? undefined;
  return {
    edit: read("edit"),
    draft: read("draft"),
    left: read("left"),
    right: read("right"),
    suggestion: read("suggestion"),
    negative: read("negative") === "true" || undefined,
  };
}

export function openComposer(compose: GetComposerParams) {
  void goto(composeUrl(compose), { shallow: true, state: { compose } });
}

export function closeComposer() {
  if (page.state.compose) history.back();
  else void goto(composeUrl(null), { replace: true, reset: false });
}

/** Closes the composer and shows the page with the saved change. */
export function finishComposing() {
  return goto(composeUrl(null), { replace: true, reset: false, refreshAll: true, state: { saved: true } });
}

export function composeLink(query: GetComposerParams) {
  const url = composeUrl(query);
  return {
    href: url.pathname + url.search,
    onclick: (event: MouseEvent) => {
      if (event.button || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
      event.preventDefault();
      openComposer(query);
    },
  };
}

export function mayCompose() {
  return !!(page.data.account || page.data.sign_in);
}
