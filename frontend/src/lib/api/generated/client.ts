import { generatedFetch } from "../client.ts";
export interface SelectionView {
  additional: number;
  detail: string;
  reference: string;
}

export interface Pair {
  left: SelectionView;
  operator: string;
  right: SelectionView;
}

export type RowContent =
  | {
      pair: Pair;
    }
  | {
      raw: string;
    };

export interface Row {
  content: RowContent;
  detail: string;
  key: string;
}

export interface Explore {
  back: string;
  error: string | null;
  next: string | null;
  rows: Row[];
  total: number | null;
  visible: string | null;
}

export interface Problem {
  message: string;
}

export type ExploreParams = {
  q?: string;
  cursor?: string;
  revision?: string;
  limit?: number;
};

export const getExploreUrl = (params?: ExploreParams) => {
  const normalizedParams = new URLSearchParams();

  Object.entries(params || {}).forEach(([key, value]) => {
    if (value !== undefined) {
      normalizedParams.append(key, value === null ? "null" : String(value));
    }
  });

  const stringifiedParams = normalizedParams.toString();

  return stringifiedParams.length > 0 ? `/api/explore?${stringifiedParams}` : `/api/explore`;
};

/**
 * @summary Search indexed mappings
 */
export const explore = async (
  params?: ExploreParams,
  options?: Parameters<typeof generatedFetch>[1],
): Promise<Explore> => {
  return generatedFetch<Explore>(getExploreUrl(params), {
    ...options,
    method: "GET",
  });
};
