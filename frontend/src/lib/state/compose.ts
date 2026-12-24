import { goto } from "$app/navigation";
import { page } from "$app/state";
import type { ComposeQuery, GetComposerParams } from "#/lib/api/generated/client.ts";

const keys = ["create", "edit", "draft", "left", "right", "suggestion", "negative"] as const;

function parameters(query: ComposeQuery): GetComposerParams {
  return {
    edit: query.edit ?? undefined,
    draft: query.draft ?? undefined,
    left: query.left ?? undefined,
    right: query.right ?? undefined,
    suggestion: query.suggestion ?? undefined,
    negative: query.negative ?? undefined,
  };
}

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
  return parameters({
    edit: searchParams.get("edit"),
    draft: searchParams.get("draft"),
    left: searchParams.get("left"),
    right: searchParams.get("right"),
    suggestion: searchParams.get("suggestion"),
    negative: searchParams.get("negative") === "true" || null,
  });
}

export function openComposer(query: ComposeQuery) {
  const compose = parameters(query);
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

export function composeLink(query: ComposeQuery) {
  const url = composeUrl(parameters(query));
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
