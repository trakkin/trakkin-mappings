import type { ReadonlyURL } from "$app/state";
import { countLabel } from "@trakkin/svelte/format";
import { preference } from "@trakkin/svelte/preferences";

type Table = keyof typeof rows;

type Position = { pageIndex: number; offset: number | null; previous: string };

/** The parameters that choose what a searchable list shows. */
export const searchParams = ["q", "filter", "source", "unmapped", "cursor"] as const;

type SearchParams = { [name in (typeof searchParams)[number]]?: string };

type Pages = {
  pageIndex: number;
  offset: number | null;
  previous?: URL;
  next?: URL;
  remember?: () => void;
};

// Estimates for the first request, before the workspace and its rows have mounted.
const rows = {
  explore: { controls: [195, 263], row: 56 },
  entry: { controls: [197, 229], row: 44 },
  contribute: { controls: [232, 300], row: 56 },
  draft: { controls: [200, 260], row: 56 },
  submissions: { controls: [187, 219], row: 56 },
};

function isPosition(value: unknown): value is Position {
  const item = value as Partial<Position> | null;
  return (
    typeof item?.previous === "string" &&
    Number.isSafeInteger(item.pageIndex) &&
    (item.offset === null || Number.isSafeInteger(item.offset))
  );
}

export function pageSize(height: number, rowHeight: number) {
  return Math.max(1, Math.min(100, Math.floor(height / rowHeight)));
}

export function pageLimit(url: ReadonlyURL, table: Table) {
  const requested = Number(url.searchParams.get("limit"));
  if (Number.isInteger(requested) && requested > 0) return Math.min(requested, 100);
  const compact = Number(window.matchMedia("(width < 40rem)").matches);
  const { controls, row } = rows[table];
  return pageSize(window.innerHeight - controls[compact], row);
}

export function listQuery(url: ReadonlyURL): SearchParams {
  return Object.fromEntries(searchParams.map((name) => [name, url.searchParams.get(name) ?? undefined]));
}

export function searchScope(url: ReadonlyURL) {
  return JSON.stringify({ ...listQuery(url), cursor: undefined });
}

/** The page with the selected row of a list, or the page in the address if no row is selected. */
export function currentPage(url: ReadonlyURL, limit: number, total: number, selected: number) {
  if (selected >= 0) return Math.floor(selected / limit);
  const last = Math.floor(Math.max(0, total - 1) / limit);
  return Math.min(Number(url.searchParams.get("page")), last);
}

function numberedPages(url: URL, limit: number, total: number): Pages {
  const pageIndex = Number(url.searchParams.get("page"));
  const link = (index: number) => {
    const target = new URL(url);
    target.searchParams.set("page", String(index));
    return target;
  };
  return {
    pageIndex,
    offset: pageIndex * limit,
    previous: pageIndex > 0 ? link(pageIndex - 1) : undefined,
    next: (pageIndex + 1) * limit < total ? link(pageIndex + 1) : undefined,
  };
}

/** Without `next`, the page number and the total tell where a page is. Otherwise `next` is a cursor. */
export function pagination(url: URL, limit: number, count: number, next?: string | null, total?: number | null): Pages {
  if (next === undefined) return numberedPages(url, limit, total ?? count);

  const cursor = url.searchParams.get("cursor") ?? "";
  const query = searchScope(url);
  const position = (id: string) =>
    preference({
      storage: "sessionStorage",
      base: url.pathname,
      name: `page:${query}:${id}`,
      valid: isPosition,
    });
  const current = cursor ? position(cursor).read() : undefined;
  const pageIndex = current?.pageIndex ?? (cursor ? 1 : 0);
  const offset = cursor ? (current?.offset ?? null) : 0;
  const previous = cursor ? new URL(url) : undefined;
  if (current?.previous) previous?.searchParams.set("cursor", current.previous);
  else previous?.searchParams.delete("cursor");
  const target = next ? new URL(url) : undefined;
  if (next) target?.searchParams.set("cursor", next);
  return {
    pageIndex,
    offset,
    previous,
    next: target,
    remember() {
      if (next)
        position(next).write({
          pageIndex: pageIndex + 1,
          offset: offset === null ? null : offset + count,
          previous: cursor,
        });
    },
  };
}

export function resultRange(
  { offset, next }: { offset: number | null; next?: unknown },
  count: number,
  total?: number | null,
) {
  if (!count || offset === null) return countLabel(count, "result");
  const end = offset + count;
  const range = count === 1 ? end.toLocaleString() : `${(offset + 1).toLocaleString()}\u2013${end.toLocaleString()}`;
  if (!next) return `${range} of ${end.toLocaleString()}`;
  return total != null && total > end ? `${range} of ${total.toLocaleString()}` : `${range} \u00b7 More results`;
}
