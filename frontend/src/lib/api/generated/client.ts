import { generatedFetch } from "../client.ts";
export type Role = (typeof Role)[keyof typeof Role];

export const Role = {
  Contributor: "Contributor",
  Maintainer: "Maintainer",
  Admin: "Admin",
} as const;

export interface Stored {
  id: number;
  login: string;
  role: Role;
  role_checked: string;
  sessions: number;
  signed_in: string;
}

export interface Listed {
  account: Stored;
  role: Role;
}

export interface Admin {
  accounts: Listed[];
  has_more: boolean;
}

export interface Attribution {
  name: string;
  note: string;
  url: string;
}

export type Context = (typeof Context)[keyof typeof Context];

export const Context = {
  mappings: "mappings",
  catalog: "catalog",
} as const;

export type CorrespondenceCollectiveItem0Item = {
  extent: string;
  label: string;
  reference: string;
  source_url: string | null;
};

export type CorrespondenceCollectiveItem1Item = {
  extent: string;
  label: string;
  reference: string;
  source_url: string | null;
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

export interface Entry {
  icon: string;
  image: string | null;
  kind: string;
  reference: string;
  source_url: string | null;
  title: string;
  year: string;
}

export interface SelectionView {
  additional: number;
  detail: string;
  media: Entry;
}

export interface IntervalView {
  extent: string;
  label: string;
  reference: string;
  source_url: string | null;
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
      entry: Entry;
    }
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

export interface Entity {
  children: Row[] | null;
  mappings: Row[];
  media: Entry;
  metadata: [string, string][];
  more: string | null;
  related: Row[];
  state: string;
  targets: string[];
}

/**
 * @nullable
 */
export type ExploreCoverage = { [key: string]: string } | null;

export interface Inspector {
  entity: Entity | null;
  mapping: Correspondence | null;
}

export interface Explore {
  back: string;
  context: Context;
  coverage: ExploreCoverage;
  error: string | null;
  inspector: Inspector;
  next: string | null;
  rows: Row[];
  selected: string;
  total: number | null;
  visible: string | null;
}

export interface Problem {
  message: string;
}

export interface SessionAccount {
  can_administer: boolean;
  csrf: string;
  id: number;
  login: string;
}

export interface Session {
  account: SessionAccount | null;
  sign_in: boolean;
}

export interface SourceSummary {
  attribution: Attribution | null;
  icon_url: string | null;
  items: number;
  mappings: number;
  namespace: string;
  published: boolean;
}

export interface Sources {
  mappings: number | null;
  sources: SourceSummary[];
}

export type GetAdminParams = {
  page?: number;
  q?: string;
};

export type GetEntityParams = {
  q?: string;
  context?: Context;
  cursor?: string;
  revision?: string;
  limit?: number;
  offset?: number;
  reference?: string;
  structure?: boolean;
};

export type ExploreParams = {
  q?: string;
  context?: Context;
  cursor?: string;
  revision?: string;
  limit?: number;
  offset?: number;
  reference?: string;
  structure?: boolean;
};

export type GetMappingParams = {
  q?: string;
  context?: Context;
  cursor?: string;
  revision?: string;
  limit?: number;
  offset?: number;
  reference?: string;
  structure?: boolean;
};

export const getGetAdminUrl = (params?: GetAdminParams) => {
  const normalizedParams = new URLSearchParams();

  Object.entries(params || {}).forEach(([key, value]) => {
    if (value !== undefined) {
      normalizedParams.append(key, value === null ? "null" : String(value));
    }
  });

  const stringifiedParams = normalizedParams.toString();

  return stringifiedParams.length > 0 ? `/api/admin?${stringifiedParams}` : `/api/admin`;
};

/**
 * @summary List recent accounts and their effective repository roles
 */
export const getAdmin = async (
  params?: GetAdminParams,
  options?: Parameters<typeof generatedFetch>[1],
): Promise<Admin> => {
  return generatedFetch<Admin>(getGetAdminUrl(params), {
    ...options,
    method: "GET",
  });
};

export const getGetEntityUrl = (params?: GetEntityParams) => {
  const normalizedParams = new URLSearchParams();

  Object.entries(params || {}).forEach(([key, value]) => {
    if (value !== undefined) {
      normalizedParams.append(key, value === null ? "null" : String(value));
    }
  });

  const stringifiedParams = normalizedParams.toString();

  return stringifiedParams.length > 0 ? `/api/entity?${stringifiedParams}` : `/api/entity`;
};

/**
 * @summary Inspect a catalog entry alongside its search results
 */
export const getEntity = async (
  params?: GetEntityParams,
  options?: Parameters<typeof generatedFetch>[1],
): Promise<Explore> => {
  return generatedFetch<Explore>(getGetEntityUrl(params), {
    ...options,
    method: "GET",
  });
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
 * @summary Search indexed mappings or catalog entries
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

export const getGetSessionUrl = () => {
  return `/api/session`;
};

/**
 * @summary Get the current account and available sign-in options
 */
export const getSession = async (options?: Parameters<typeof generatedFetch>[1]): Promise<Session> => {
  return generatedFetch<Session>(getGetSessionUrl(), {
    ...options,
    method: "GET",
  });
};

export const getListSourcesUrl = () => {
  return `/api/sources`;
};

/**
 * @summary List ingested item counts, reviewed mapping counts and data providers
 */
export const listSources = async (options?: Parameters<typeof generatedFetch>[1]): Promise<Sources> => {
  return generatedFetch<Sources>(getListSourcesUrl(), {
    ...options,
    method: "GET",
  });
};
