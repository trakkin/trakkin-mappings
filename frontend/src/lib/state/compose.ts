import type { ComposeQuery, GetComposerParams } from "$/lib/api/generated/client";
import { goto, pushState } from "$app/navigation";
import { page } from "$app/state";

const keys = ["create", "edit", "staged", "root", "counterpart", "suggestion", "negative"] as const;

function parameters(query: ComposeQuery): GetComposerParams {
  return {
    edit: query.edit ?? undefined,
    staged: query.staged ?? undefined,
    root: query.root ?? undefined,
    counterpart: query.counterpart ?? undefined,
    suggestion: query.suggestion ?? undefined,
    negative: query.negative ?? undefined,
  };
}

function composeUrl(url: URL, query: GetComposerParams | null) {
  const next = new URL(url);
  for (const key of keys) next.searchParams.delete(key);
  const entries = Object.entries(query ?? {}).filter(([, value]) => value !== undefined);
  if (query && !entries.length) next.searchParams.set("create", "1");
  for (const [key, value] of entries) next.searchParams.set(key, String(value));
  return next;
}

export function composing(): GetComposerParams | null {
  if (page.state.compose) return page.state.compose;
  const { searchParams } = page.url;
  if (!keys.some((key) => searchParams.has(key))) return null;
  return parameters({
    edit: searchParams.get("edit"),
    staged: searchParams.get("staged"),
    root: searchParams.get("root"),
    counterpart: searchParams.get("counterpart"),
    suggestion: searchParams.get("suggestion"),
    negative: searchParams.get("negative") === "true" || null,
  });
}

export function openComposer(query: ComposeQuery) {
  const compose = parameters(query);
  pushState(composeUrl(page.url, compose), { compose });
}

export function closeComposer() {
  if (page.state.compose) history.back();
  else void goto(composeUrl(page.url, null), { replaceState: true, keepFocus: true, noScroll: true });
}

export function composeLink(query: ComposeQuery) {
  const url = composeUrl(page.url, parameters(query));
  return {
    href: url.pathname + url.search,
    onclick: (event: MouseEvent) => {
      if (event.button || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
      event.preventDefault();
      openComposer(query);
    },
  };
}
