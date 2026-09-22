import { generatedFetch } from "../client.ts";
export type CorrespondenceCollectiveItem0Item = {
  extent: string;
  label: string;
  reference: string;
};

export type CorrespondenceCollectiveItem1Item = {
  extent: string;
  label: string;
  reference: string;
};

export type CorrespondenceOverviewItem0Item = {
  label: string;
  number: number;
  percent: number;
};

export type CorrespondenceOverviewItem1Item = {
  label: string;
  number: number;
  percent: number;
};

export interface SelectionView {
  additional: number;
  detail: string;
  reference: string;
}

export interface IntervalView {
  extent: string;
  label: string;
  reference: string;
}

export interface SegmentView {
  number: number;
  origin: IntervalView;
  target: IntervalView;
}

export interface Correspondence {
  alignment_label: string;
  annotations: string[];
  collective: [CorrespondenceCollectiveItem0Item[], CorrespondenceCollectiveItem1Item[]] | null;
  coverage: [number, number] | null;
  left: SelectionView[];
  left_mode: string;
  more: string | null;
  operator: string;
  overview: [CorrespondenceOverviewItem0Item[], CorrespondenceOverviewItem1Item[]] | null;
  positional: boolean;
  provenance: string;
  raw: string;
  relation: string;
  remaining: boolean;
  right: SelectionView[];
  right_mode: string;
  segments: SegmentView[];
  structural: boolean;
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
  href: string;
  key: string;
}

export interface Explore {
  back: string;
  error: string | null;
  mapping: null | Correspondence;
  next: string | null;
  rows: Row[];
  selected: string;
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
  offset?: number;
};

export type GetMappingParams = {
  q?: string;
  cursor?: string;
  revision?: string;
  limit?: number;
  offset?: number;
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

export const getGetMappingUrl = (id: string, params?: GetMappingParams) => {
  const normalizedParams = new URLSearchParams();

  Object.entries(params || {}).forEach(([key, value]) => {
    if (value !== undefined) {
      normalizedParams.append(key, value === null ? "null" : String(value));
    }
  });

  const stringifiedParams = normalizedParams.toString();

  return stringifiedParams.length > 0
    ? `/api/mapping/${encodeURIComponent(String(id))}?${stringifiedParams}`
    : `/api/mapping/${encodeURIComponent(String(id))}`;
};

/**
 * @summary Inspect a reviewed mapping at the selected revision
 */
export const getMapping = async (
  id: string,
  params?: GetMappingParams,
  options?: Parameters<typeof generatedFetch>[1],
): Promise<Explore> => {
  return generatedFetch<Explore>(getGetMappingUrl(id, params), {
    ...options,
    method: "GET",
  });
};
