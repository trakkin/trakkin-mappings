import { preference } from "@trakkin/svelte/preferences";

type Table = keyof typeof compact;

type Position = { pageIndex: number; offset: number | null; previous: string };

type Pages = {
  pageIndex: number;
  offset: number | null;
  previous?: URL;
  next?: URL;
  remember?: () => void;
};

const compact = {
  mappings: { controls: 285, row: 135 },
  catalog: { controls: 285, row: 75 },
  draft: { controls: 210, row: 135 },
  submitted: { controls: 210, row: 65 },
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

export function tableParams(url: URL, table: Table) {
  const params = Object.fromEntries(url.searchParams);
  const requested = Number(params.limit);
  if (Number.isInteger(requested) && requested > 0) return { ...params, limit: Math.min(requested, 100) };

  // Estimate the first request before the workspace and its rows have mounted.
  const { controls, row } = window.matchMedia("(width < 40rem)").matches
    ? compact[table]
    : { controls: 181, row: table === "submitted" ? 65 : 55 };
  return { ...params, limit: pageSize(window.innerHeight - controls, row) };
}

export function searchScope(url: URL) {
  const query = new URLSearchParams(url.search);
  query.delete("cursor");
  query.delete("limit");
  return query.toString();
}

function draftPages(current: URL, total: number): Pages {
  const pageIndex = Number(current.searchParams.get("page"));
  const limit = Number(current.searchParams.get("limit"));
  const link = (index: number) => {
    const target = new URL(current);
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

export function pagination(url: URL, count: number, next?: string | null, total?: number | null): Pages {
  if (total != null && url.searchParams.has("page")) return draftPages(url, total);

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
  const target = next ? new URL(next, url) : undefined;
  const following = target?.searchParams.get("cursor");
  return {
    pageIndex,
    offset,
    previous,
    next: target,
    remember() {
      if (following)
        position(following).write({
          pageIndex: pageIndex + 1,
          offset: offset === null ? null : offset + count,
          previous: cursor,
        });
    },
  };
}

export function resultRange({ offset, next }: Pages, count: number, total?: number | null) {
  if (!count || offset === null) return `${count} ${count === 1 ? "result" : "results"}`;
  const end = offset + count;
  const range = count === 1 ? end.toLocaleString() : `${(offset + 1).toLocaleString()}\u2013${end.toLocaleString()}`;
  if (!next) return `${range} of ${end.toLocaleString()}`;
  return total != null && total > end ? `${range} of ${total.toLocaleString()}` : `${range} \u00b7 More results`;
}
