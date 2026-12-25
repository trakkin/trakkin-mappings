import { generatedFetch } from "#/lib/api/client.ts";
export interface AcceptedJob {
  id: number;
}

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
  role_checked_at: string;
  sessions: number;
  signed_in_at: string;
}

export interface Listed {
  account: Stored;
  role: Role;
}

export interface Admin {
  accounts: Listed[];
  corpus: string | null;
  has_more: boolean;
  maintenance: boolean;
  publishing: boolean;
  repository: string;
}

export interface Agreement {
  title: string;
  url: string;
}

/**
 * Consecutive positions of an entry, open-ended without a last one.
 */
export interface Place {
  first: string;
  last: string | null;
  unit: string;
  within: string;
}

export interface Position {
  date: string | null;
  place: Place;
  title: string | null;
}

export interface Aligned {
  left: Position | null;
  right: Position | null;
}

export type Arity = (typeof Arity)[keyof typeof Arity];

export const Arity = {
  none: "none",
  one: "one",
  pair: "pair",
  list: "list",
} as const;

export interface Attribution {
  name: string;
  note: string;
  url: string;
}

export interface Entry {
  image: string | null;
  kind: string;
  other_title: string | null;
  reference: string;
  source_url: string | null;
  title: string;
  year: string;
}

export type CatalogEntry = Entry & {
  has_parts: boolean;
  mapped: string[];
};

export type Kind = (typeof Kind)[keyof typeof Kind];

export const Kind = {
  text: "text",
  integer: "integer",
  number: "number",
} as const;

export type FilterOperator = (typeof FilterOperator)[keyof typeof FilterOperator];

export const FilterOperator = {
  eq: "eq",
  ne: "ne",
  ct: "ct",
  ol: "ol",
  il: "il",
  ni: "ni",
  ge: "ge",
  le: "le",
  bt: "bt",
  nn: "nn",
  nl: "nl",
} as const;

export interface Field {
  group: string;
  kind: Kind;
  label: string;
  name: string;
  operators: FilterOperator[];
  options: [string, string][];
  restricted: boolean;
}

export interface Limits {
  bytes: number;
  fields: number;
  values: number;
}

export interface Description {
  arity: Arity;
  hint?: string | null;
  label: string;
  suggest: boolean;
}

export interface SearchHints {
  fields: Field[];
  limits: Limits;
  operators: Partial<Record<"eq" | "ne" | "ct" | "ol" | "il" | "ni" | "ge" | "le" | "bt" | "nn" | "nl", Description>>;
}

export interface Catalog {
  entries: CatalogEntry[];
  error: string | null;
  indexed: boolean;
  next: string | null;
  search_hints: SearchHints;
  total: number | null;
}

export type Change = (typeof Change)[keyof typeof Change];

export const Change = {
  added: "added",
  updated: "updated",
  removed: "removed",
} as const;

export interface MappedEntry {
  entry: Entry;
  places: Place[];
}

/**
 * The entries that a mapping connects, and which of their positions.
 */
export interface Pair {
  left: MappedEntry[];
  operator: string;
  relation: string;
  right: MappedEntry[];
}

export type Comparison = Pair & {
  positions: Aligned[];
  record: string;
};

export interface ChangeDetails {
  after: string | null;
  before: string | null;
  change: Change;
  comparison: Comparison | null;
  findings: string[];
  key: string;
}

export interface Coverage {
  added: number;
  label: string;
  linked: number;
}

export interface ChangedMapping {
  added: string[];
  coverage: Coverage[];
  entry: Entry;
  key: string;
  pair: Pair;
  places: Place[];
  removed: string[];
}

export interface EntryChanges {
  added: number;
  complete: boolean;
  removed: number;
  source: string;
  updated: number;
}

export interface MappingChanges {
  added: number;
  removed: number;
  sources: string;
  updated: number;
}

export interface Day {
  day: string;
  entries: EntryChanges[];
  mappings: MappingChanges[];
}

export interface Changelog {
  days: Day[];
  earlier: string | null;
  first: string | null;
  last: string | null;
  later: string | null;
}

export interface ComposeQuery {
  draft?: string | null;
  edit?: string | null;
  left?: string | null;
  negative?: boolean | null;
  right?: string | null;
  suggestion?: string | null;
}

export interface EditContext {
  draft: string | null;
  expected: string | null;
  original: string | null;
  suggestion: string | null;
  version: number;
}

export type DimensionRole = (typeof DimensionRole)[keyof typeof DimensionRole];

export const DimensionRole = {
  view: "view",
  segment: "segment",
  ordinal: "ordinal",
} as const;

export interface MappingField {
  name: string;
  role: DimensionRole;
}

export interface MappingPart {
  fields: MappingField[];
  target: string;
}

export interface MappingEntry {
  entry: Entry;
  parts: MappingPart[];
}

/**
 * How the selections on one side combine.
 */
export type Composition = (typeof Composition)[keyof typeof Composition];

export const Composition = {
  single: "single",
  ordered: "ordered",
  collective: "collective",
} as const;

/**
 * An exact value, an inclusive range, or a set of values.
 */
export type ValueForm =
  | {
      kind: "exact";
      value: string;
    }
  | {
      kind: "range";
      lower: string;
      upper: string;
    }
  | {
      kind: "set";
      values: string[];
    };

/**
 * A field value that narrows a selection.
 */
export type PredicateForm = ValueForm & {
  name: string;
};

/**
 * Content selected from one entry.
 */
export interface SelectionForm {
  end: string;
  predicates: PredicateForm[];
  reference: string;
  start: string;
  target: string;
  weight: string;
}

/**
 * One side of a mapping statement and how its selections combine.
 */
export interface ExpressionForm {
  mode: Composition;
  selections: SelectionForm[];
}

/**
 * How the left side relates to the right side.
 */
export type Operator = (typeof Operator)[keyof typeof Operator];

export const Operator = {
  "<=>": "<=>",
  "=>": "=>",
  "!<=>": "!<=>",
  "!=>": "!=>",
} as const;

/**
 * A mapping statement in guided form.
 */
export interface StatementForm {
  left: ExpressionForm;
  operator: Operator;
  right: ExpressionForm;
}

export type MappingDraftEntries = { [key: string]: MappingEntry };

export interface MappingDraft {
  entries: MappingDraftEntries;
  form: StatementForm | null;
  text: string;
}

export interface Composer {
  context: EditContext;
  draft: MappingDraft;
}

export interface Discard {
  csrf: string;
  key?: string | null;
  version: number;
}

export interface Dismissal {
  csrf: string;
  version: string;
}

export interface DraftChange {
  change: Change;
  findings: string[];
  key: string;
  pair: Pair | null;
}

export interface Draft {
  changes: DraftChange[];
  updates: number | null;
  version: number;
}

export interface Highlight {
  end: number;
  start: number;
}

export interface Line {
  highlight: Highlight | null;
  missing_newline: boolean;
  new: number | null;
  old: number | null;
  text: string;
}

export interface Hunk {
  groups: Line[][];
  header: string;
}

export interface Stats {
  additions: number;
  deletions: number;
}

export interface FileDiff {
  hunks: Hunk[] | null;
  index: number;
  path: string;
  stats: Stats;
  status: string;
}

export interface PatchDiff {
  files: FileDiff[];
  stats: Stats;
}

export interface DraftPreview {
  agreement: Agreement | null;
  author_email: string;
  base_branch: string;
  changes: number;
  diff: PatchDiff;
  repository: string;
  revision: string;
  token: string;
  updates: number | null;
  version: number;
}

export type EditAction = (typeof EditAction)[keyof typeof EditAction];

export const EditAction = {
  check: "check",
  save: "save",
  remove: "remove",
} as const;

export interface Edit {
  action: EditAction;
  context: EditContext;
  csrf: string;
  form?: StatementForm | null;
  text?: string;
}

export interface EntryConnection {
  here: Place[];
  mappings: string[];
  there: Place[];
  to: string;
  via: string | null;
}

export type EntryDetailsEntries = { [key: string]: Entry };

/**
 * Connects `count` parts, one by one, to consecutive positions. A single part can lead to several
 * places, and without any it leads to the entry itself.
 */
export interface PartConnection {
  count: number;
  date: string | null;
  first: number;
  mappings: string[];
  places: Place[];
  title: string | null;
  to: string;
  via: string | null;
}

export interface Part {
  date: string | null;
  dimension: string;
  label: string;
  parent: number | null;
  regular: boolean;
  target: string | null;
  title: string | null;
  unit: string;
  value: string;
}

export type ViewAt = { [key: string]: string };

export interface View {
  at: ViewAt;
  key: string;
  label: string;
}

export interface EntryDetails {
  compose: ComposeQuery | null;
  connections: EntryConnection[];
  entries: EntryDetailsEntries;
  entry: Entry;
  incomplete: boolean;
  metadata: [string, string][];
  part_connections: PartConnection[];
  parts: Part[];
  state: string;
  status: string | null;
  view: string;
  views: View[];
}

export interface Fact {
  label: string;
  left: string | null;
  right: string | null;
}

export type Job = (typeof Job)[keyof typeof Job];

export const Job = {
  sync: "sync",
  index: "index",
  corpus: "corpus",
  discovery: "discovery",
} as const;

export type JobAction =
  | {
      action: "run";
      csrf: string;
      job: Job;
      source?: string | null;
    }
  | {
      action: "cancel";
      csrf: string;
      id: number;
    };

export type Origin = (typeof Origin)[keyof typeof Origin];

export const Origin = {
  admin: "admin",
  cli: "cli",
  schedule: "schedule",
  startup: "startup",
} as const;

export type Status = (typeof Status)[keyof typeof Status];

export const Status = {
  queued: "queued",
  running: "running",
  finalizing: "finalizing",
  cancelling: "cancelling",
  cancelled: "cancelled",
  succeeded: "succeeded",
  failed: "failed",
} as const;

export interface Run {
  finished_at?: string | null;
  id: number;
  job: Job;
  origin: Origin;
  progress?: string | null;
  queued_at: string;
  source?: string | null;
  started_at?: string | null;
  status: Status;
}

export interface Timing {
  expression?: string | null;
  job: Job;
  last_success?: string | null;
  next_run?: string | null;
}

export interface Overview {
  active: Run[];
  has_more: boolean;
  recent: Run[];
  timings: Timing[];
}

export interface Jobs {
  auto_publish: boolean;
  corpus: boolean;
  discovery: boolean;
  overview: Overview;
  sources: string[];
}

/**
 * The positions of an entry that aren't connected to anything at the other source.
 */
export interface LeftOver {
  count: number;
  places: Place[];
  total: number;
  view: string;
}

/**
 * A side of a mapping statement.
 */
export type Side = (typeof Side)[keyof typeof Side];

export const Side = {
  left: "left",
  right: "right",
} as const;

/**
 * A selection on one side of a statement.
 */
export interface Location {
  index: number;
  side: Side;
}

export type SubmissionAction = (typeof SubmissionAction)[keyof typeof SubmissionAction];

export const SubmissionAction = {
  edit: "edit",
  withdraw: "withdraw",
  refresh: "refresh",
  retry: "retry",
} as const;

export interface Manage {
  action: SubmissionAction;
  csrf: string;
  id: number;
  version: number;
}

export interface Mapping {
  comparison: Comparison;
  edit: ComposeQuery;
  id: string;
}

export type MappingCheckEntries = { [key: string]: MappingEntry };

/**
 * Whether a diagnostic blocks the mapping.
 */
export type Severity = (typeof Severity)[keyof typeof Severity];

export const Severity = {
  error: "error",
  warning: "warning",
} as const;

export interface MappingDiagnostic {
  location: Location | null;
  message: string;
  severity: Severity;
}

export interface MappingCheck {
  diagnostics: MappingDiagnostic[];
  entries: MappingCheckEntries;
  form: StatementForm | null;
  record: string | null;
}

export type MappingPositionContext = { [key: string]: string };

export type MappingPositionCoordinates = { [key: string]: string };

export interface MappingPosition {
  context: MappingPositionContext;
  coordinates: MappingPositionCoordinates;
  date: string | null;
  label: string;
  minutes: number | null;
  title: string | null;
  within: string;
}

export type MappingPositionViewContext = { [key: string]: string };

export interface MappingPositionView {
  context: MappingPositionViewContext;
  cursor: string;
}

export interface MappingPositions {
  complete: boolean;
  next: string | null;
  rows: MappingPosition[];
  views: MappingPositionView[];
}

export type PartlyMappedEntry = LeftOver & {
  entry: Entry;
};

export interface PartlyMappedPair {
  left: PartlyMappedEntry;
  mapped: number;
  right: PartlyMappedEntry;
  version: string;
}

export interface PartlyMappedPage {
  error: string | null;
  next: string | null;
  pairs: PartlyMappedPair[];
  search_hints: SearchHints;
  total: number | null;
}

export interface Problem {
  message: string;
}

export type PullStatus = (typeof PullStatus)[keyof typeof PullStatus];

export const PullStatus = {
  opening: "opening",
  open: "open",
  approved: "approved",
  changes_requested: "changes_requested",
  changed: "changed",
  closed: "closed",
  merged: "merged",
} as const;

export interface SourceLabel {
  icon_url: string | null;
  name: string;
}

export type SessionSources = { [key: string]: SourceLabel };

export interface SessionAccount {
  can_administer: boolean;
  can_review: boolean;
  csrf: string;
  draft: number;
  id: number;
  login: string;
}

export interface Session {
  account: SessionAccount | null;
  runner: string | null;
  sign_in: boolean;
  sources: SessionSources;
}

export type TypeSummaryMapped = { [key: string]: number };

export interface TypeSummary {
  entries: number;
  label: string;
  mapped: TypeSummaryMapped;
}

export interface SourceSummary {
  attribution: Attribution | null;
  entries: number;
  icon_url: string | null;
  mappings: number;
  namespace: string;
  types: TypeSummary[];
}

export interface Sources {
  mappings: number | null;
  sources: SourceSummary[];
}

/**
 * A pull request and the changes that were last submitted to it.
 */
export interface Submission {
  changes: number;
  delivered: boolean;
  id: number;
  login: string;
  pull_number: number | null;
  repository: string;
  status: PullStatus;
  submitted_at: string;
  version: number;
}

export interface Submissions {
  next: string | null;
  submissions: Submission[];
}

export interface Submit {
  accepted_agreement?: string | null;
  csrf: string;
  direct: boolean;
  preview: string;
  version: number;
}

export interface SuggestedMapping {
  comparison: Comparison;
  confidence: number | null;
  current: boolean;
  deny: ComposeQuery;
  edit: ComposeQuery;
  eligible: boolean;
  proposal: string;
}

export interface SuggestedPair {
  current: boolean;
  evidence: string[];
  left: Entry;
  operator: string;
  proposals: string[];
  right: Entry;
}

export interface Suggestion {
  evidence: string[];
  facts: Fact[];
  mappings: SuggestedMapping[];
}

export type SuggestionAction = (typeof SuggestionAction)[keyof typeof SuggestionAction];

export const SuggestionAction = {
  accept: "accept",
  dismiss: "dismiss",
} as const;

export interface SuggestionDecision {
  action: SuggestionAction;
  csrf: string;
  proposals: string[];
  version: number;
}

export interface Suggestions {
  capacity: number;
  draft_version: number;
  error: string | null;
  next: string | null;
  pairs: SuggestedPair[];
  search_hints: SearchHints;
  total: number | null;
}

export type GetAdminParams = {
  page?: number;
  q?: string;
};

export type GetJobsParams = {
  page?: number;
  job?: Job;
};

export type GetChangelogParams = {
  date?: string;
};

export type ListChangedMappingsParams = {
  change: Change;
  sources?: string;
  offset?: number;
  limit?: number;
};

export type GetComposerParams = {
  edit?: string;
  draft?: string;
  left?: string;
  right?: string;
  suggestion?: string;
  negative?: boolean;
};

export type GetPositionsParams = {
  reference: string;
  target: string;
  cursor?: string;
};

export type GetDraftChangeParams = {
  key: string;
};

export type PreviewDraftParams = {
  file?: number;
};

export type ListEntriesParams = {
  q?: string;
  filter?: string;
  source?: string;
  unmapped?: string;
  cursor?: string;
  limit?: number;
};

export type GetEntryParams = {
  reference: string;
  view?: string;
  compare?: string;
};

export type GetMappingsParams = {
  ids: string;
};

export type ListPartlyMappedParams = {
  q?: string;
  filter?: string;
  source?: string;
  unmapped?: string;
  cursor?: string;
  limit?: number;
};

export type PickEntriesParams = {
  q: string;
  source?: string;
};

export type GetSubmissionParams = {
  id: number;
};

export type ListSubmissionsParams = {
  review?: boolean;
  cursor?: number;
  limit?: number;
};

export type GetSuggestionParams = {
  proposals: string;
};

export type ListSuggestionsParams = {
  q?: string;
  filter?: string;
  source?: string;
  unmapped?: string;
  cursor?: string;
  limit?: number;
};

const getHeaders = (
  ...sources: (
    | RequestInit["headers"]
    | Record<string, string | number | boolean | bigint | readonly string[] | undefined>
  )[]
) => {
  const seen = new Set<string>();
  const layers: [string, string | readonly string[]][][] = [];
  for (const source of sources.reverse()) {
    if (!source) continue;
    const entries =
      source instanceof Headers
        ? source.entries()
        : Symbol.iterator in source
          ? Array.from(source as Iterable<Iterable<string>>, (entry) => Array.from(entry) as [string, string])
          : Object.entries<string | number | boolean | bigint | readonly string[] | undefined>(source);
    const layer: [string, string | readonly string[]][] = [];
    for (const [name, value] of entries) {
      if (value !== undefined && !seen.has(name.toLowerCase()))
        layer.push([name, typeof value === "object" ? value : String(value)]);
    }
    for (const [name] of layer) seen.add(name.toLowerCase());
    layers.push(layer);
  }
  return Object.fromEntries(layers.reverse().flat()) as Extract<RequestInit["headers"], Record<string, unknown>>;
};

const jsonRequestOptions = <Method extends string>(
  method: Method,
  body: unknown,
  headers: globalThis.Parameters<typeof getHeaders>[number],
) => ({
  method,
  headers: getHeaders({ "Content-Type": "application/json" }, headers),
  body: JSON.stringify(body),
});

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

export const getGetJobsUrl = (params?: GetJobsParams) => {
  const normalizedParams = new URLSearchParams();

  Object.entries(params || {}).forEach(([key, value]) => {
    if (value !== undefined) {
      normalizedParams.append(key, value === null ? "null" : String(value));
    }
  });

  const stringifiedParams = normalizedParams.toString();

  return stringifiedParams.length > 0 ? `/api/admin/jobs?${stringifiedParams}` : `/api/admin/jobs`;
};

/**
 * @summary List maintenance schedules, active jobs and recent attempts
 */
export const getJobs = async (
  params?: GetJobsParams,
  options?: Parameters<typeof generatedFetch>[1],
): Promise<Jobs> => {
  return generatedFetch<Jobs>(getGetJobsUrl(params), {
    ...options,
    method: "GET",
  });
};

export const getManageJobUrl = () => {
  return `/api/admin/jobs`;
};

/**
 * @summary Queue a maintenance job or request cancellation
 */
export const manageJob = async (
  jobAction: JobAction,
  options?: Parameters<typeof generatedFetch>[1],
): Promise<AcceptedJob> => {
  return generatedFetch<AcceptedJob>(getManageJobUrl(), {
    ...options,
    ...jsonRequestOptions("POST", jobAction, options?.headers),
  });
};

export const getGetChangelogUrl = (params?: GetChangelogParams) => {
  const normalizedParams = new URLSearchParams();

  Object.entries(params || {}).forEach(([key, value]) => {
    if (value !== undefined) {
      normalizedParams.append(key, value === null ? "null" : String(value));
    }
  });

  const stringifiedParams = normalizedParams.toString();

  return stringifiedParams.length > 0 ? `/api/changelog?${stringifiedParams}` : `/api/changelog`;
};

/**
 * @summary List the days on which mappings or source entries changed
 */
export const getChangelog = async (
  params?: GetChangelogParams,
  options?: Parameters<typeof generatedFetch>[1],
): Promise<Changelog> => {
  return generatedFetch<Changelog>(getGetChangelogUrl(params), {
    ...options,
    method: "GET",
  });
};

export const getListChangedMappingsUrl = (day: string, params: ListChangedMappingsParams) => {
  const normalizedParams = new URLSearchParams();

  Object.entries(params || {}).forEach(([key, value]) => {
    if (value !== undefined) {
      normalizedParams.append(key, value === null ? "null" : String(value));
    }
  });

  const stringifiedParams = normalizedParams.toString();

  return stringifiedParams.length > 0
    ? `/api/changelog/${encodeURIComponent(String(day))}?${stringifiedParams}`
    : `/api/changelog/${encodeURIComponent(String(day))}`;
};

/**
 * @summary List the mappings that changed on one day
 */
export const listChangedMappings = async (
  day: string,
  params: ListChangedMappingsParams,
  options?: Parameters<typeof generatedFetch>[1],
): Promise<ChangedMapping[]> => {
  return generatedFetch<ChangedMapping[]>(getListChangedMappingsUrl(day, params), {
    ...options,
    method: "GET",
  });
};

export const getGetComposerUrl = (params?: GetComposerParams) => {
  const normalizedParams = new URLSearchParams();

  Object.entries(params || {}).forEach(([key, value]) => {
    if (value !== undefined) {
      normalizedParams.append(key, value === null ? "null" : String(value));
    }
  });

  const stringifiedParams = normalizedParams.toString();

  return stringifiedParams.length > 0 ? `/api/compose?${stringifiedParams}` : `/api/compose`;
};

/**
 * @summary Open a changed, suggested or reviewed mapping for editing
 */
export const getComposer = async (
  params?: GetComposerParams,
  options?: Parameters<typeof generatedFetch>[1],
): Promise<Composer> => {
  return generatedFetch<Composer>(getGetComposerUrl(params), {
    ...options,
    method: "GET",
  });
};

export const getEditMappingUrl = () => {
  return `/api/compose`;
};

/**
 * @summary Check a mapping, or save its change or removal to your draft
 */
export const editMapping = async (
  edit: Edit,
  options?: Parameters<typeof generatedFetch>[1],
): Promise<MappingCheck | void> => {
  return generatedFetch<MappingCheck | void>(getEditMappingUrl(), {
    ...options,
    ...jsonRequestOptions("POST", edit, options?.headers),
  });
};

export const getGetPositionsUrl = (params: GetPositionsParams) => {
  const normalizedParams = new URLSearchParams();

  Object.entries(params || {}).forEach(([key, value]) => {
    if (value !== undefined) {
      normalizedParams.append(key, value === null ? "null" : String(value));
    }
  });

  const stringifiedParams = normalizedParams.toString();

  return stringifiedParams.length > 0 ? `/api/compose/positions?${stringifiedParams}` : `/api/compose/positions`;
};

/**
 * @summary List positions within a source entry
 */
export const getPositions = async (
  params: GetPositionsParams,
  options?: Parameters<typeof generatedFetch>[1],
): Promise<MappingPositions> => {
  return generatedFetch<MappingPositions>(getGetPositionsUrl(params), {
    ...options,
    method: "GET",
  });
};

export const getGetDraftUrl = () => {
  return `/api/draft`;
};

/**
 * @summary List the changes in your draft
 */
export const getDraft = async (options?: Parameters<typeof generatedFetch>[1]): Promise<Draft> => {
  return generatedFetch<Draft>(getGetDraftUrl(), {
    ...options,
    method: "GET",
  });
};

export const getGetDraftChangeUrl = (params: GetDraftChangeParams) => {
  const normalizedParams = new URLSearchParams();

  Object.entries(params || {}).forEach(([key, value]) => {
    if (value !== undefined) {
      normalizedParams.append(key, value === null ? "null" : String(value));
    }
  });

  const stringifiedParams = normalizedParams.toString();

  return stringifiedParams.length > 0 ? `/api/draft/change?${stringifiedParams}` : `/api/draft/change`;
};

/**
 * @summary Compare the two sides of a changed mapping
 */
export const getDraftChange = async (
  params: GetDraftChangeParams,
  options?: Parameters<typeof generatedFetch>[1],
): Promise<ChangeDetails> => {
  return generatedFetch<ChangeDetails>(getGetDraftChangeUrl(params), {
    ...options,
    method: "GET",
  });
};

export const getDiscardDraftUrl = () => {
  return `/api/draft/discard`;
};

/**
 * @summary Discard one change or the whole draft
 */
export const discardDraft = async (discard: Discard, options?: Parameters<typeof generatedFetch>[1]): Promise<void> => {
  return generatedFetch<void>(getDiscardDraftUrl(), {
    ...options,
    ...jsonRequestOptions("POST", discard, options?.headers),
  });
};

export const getPreviewDraftUrl = (params?: PreviewDraftParams) => {
  const normalizedParams = new URLSearchParams();

  Object.entries(params || {}).forEach(([key, value]) => {
    if (value !== undefined) {
      normalizedParams.append(key, value === null ? "null" : String(value));
    }
  });

  const stringifiedParams = normalizedParams.toString();

  return stringifiedParams.length > 0 ? `/api/draft/preview?${stringifiedParams}` : `/api/draft/preview`;
};

/**
 * @summary Check your draft against the mapping repository and show its patch
 */
export const previewDraft = async (
  params?: PreviewDraftParams,
  options?: Parameters<typeof generatedFetch>[1],
): Promise<DraftPreview> => {
  return generatedFetch<DraftPreview>(getPreviewDraftUrl(params), {
    ...options,
    method: "GET",
  });
};

export const getSubmitDraftUrl = () => {
  return `/api/draft/submit`;
};

/**
 * @summary Open or update a pull request, or publish directly as an administrator
 */
export const submitDraft = async (submit: Submit, options?: Parameters<typeof generatedFetch>[1]): Promise<void> => {
  return generatedFetch<void>(getSubmitDraftUrl(), {
    ...options,
    ...jsonRequestOptions("POST", submit, options?.headers),
  });
};

export const getListEntriesUrl = (params?: ListEntriesParams) => {
  const normalizedParams = new URLSearchParams();

  Object.entries(params || {}).forEach(([key, value]) => {
    if (value !== undefined) {
      normalizedParams.append(key, value === null ? "null" : String(value));
    }
  });

  const stringifiedParams = normalizedParams.toString();

  return stringifiedParams.length > 0 ? `/api/entries?${stringifiedParams}` : `/api/entries`;
};

/**
 * @summary Search catalog entries
 */
export const listEntries = async (
  params?: ListEntriesParams,
  options?: Parameters<typeof generatedFetch>[1],
): Promise<Catalog> => {
  return generatedFetch<Catalog>(getListEntriesUrl(params), {
    ...options,
    method: "GET",
  });
};

export const getGetEntryUrl = (params: GetEntryParams) => {
  const normalizedParams = new URLSearchParams();

  Object.entries(params || {}).forEach(([key, value]) => {
    if (value !== undefined) {
      normalizedParams.append(key, value === null ? "null" : String(value));
    }
  });

  const stringifiedParams = normalizedParams.toString();

  return stringifiedParams.length > 0 ? `/api/entry?${stringifiedParams}` : `/api/entry`;
};

/**
 * @summary Show an entry, its parts and what they are mapped to
 */
export const getEntry = async (
  params: GetEntryParams,
  options?: Parameters<typeof generatedFetch>[1],
): Promise<EntryDetails> => {
  return generatedFetch<EntryDetails>(getGetEntryUrl(params), {
    ...options,
    method: "GET",
  });
};

export const getGetMappingsUrl = (params: GetMappingsParams) => {
  const normalizedParams = new URLSearchParams();

  Object.entries(params || {}).forEach(([key, value]) => {
    if (value !== undefined) {
      normalizedParams.append(key, value === null ? "null" : String(value));
    }
  });

  const stringifiedParams = normalizedParams.toString();

  return stringifiedParams.length > 0 ? `/api/mappings?${stringifiedParams}` : `/api/mappings`;
};

/**
 * @summary Compare the two sides of reviewed mappings
 */
export const getMappings = async (
  params: GetMappingsParams,
  options?: Parameters<typeof generatedFetch>[1],
): Promise<Mapping[]> => {
  return generatedFetch<Mapping[]>(getGetMappingsUrl(params), {
    ...options,
    method: "GET",
  });
};

export const getListPartlyMappedUrl = (params?: ListPartlyMappedParams) => {
  const normalizedParams = new URLSearchParams();

  Object.entries(params || {}).forEach(([key, value]) => {
    if (value !== undefined) {
      normalizedParams.append(key, value === null ? "null" : String(value));
    }
  });

  const stringifiedParams = normalizedParams.toString();

  return stringifiedParams.length > 0 ? `/api/partly-mapped?${stringifiedParams}` : `/api/partly-mapped`;
};

/**
 * @summary Search the mapped pairs of entries that both have positions left over
 */
export const listPartlyMapped = async (
  params?: ListPartlyMappedParams,
  options?: Parameters<typeof generatedFetch>[1],
): Promise<PartlyMappedPage> => {
  return generatedFetch<PartlyMappedPage>(getListPartlyMappedUrl(params), {
    ...options,
    method: "GET",
  });
};

export const getDismissPartlyMappedUrl = () => {
  return `/api/partly-mapped`;
};

/**
 * @summary Hide a pair until other positions are left over
 */
export const dismissPartlyMapped = async (
  dismissal: Dismissal,
  options?: Parameters<typeof generatedFetch>[1],
): Promise<void> => {
  return generatedFetch<void>(getDismissPartlyMappedUrl(), {
    ...options,
    ...jsonRequestOptions("POST", dismissal, options?.headers),
  });
};

export const getPickEntriesUrl = (params: PickEntriesParams) => {
  const normalizedParams = new URLSearchParams();

  Object.entries(params || {}).forEach(([key, value]) => {
    if (value !== undefined) {
      normalizedParams.append(key, value === null ? "null" : String(value));
    }
  });

  const stringifiedParams = normalizedParams.toString();

  return stringifiedParams.length > 0 ? `/api/picker?${stringifiedParams}` : `/api/picker`;
};

/**
 * @summary Find entries by title or native reference
 */
export const pickEntries = async (
  params: PickEntriesParams,
  options?: Parameters<typeof generatedFetch>[1],
): Promise<MappingEntry[]> => {
  return generatedFetch<MappingEntry[]>(getPickEntriesUrl(params), {
    ...options,
    method: "GET",
  });
};

export const getGetSessionUrl = () => {
  return `/api/session`;
};

/**
 * @summary Get the runner's sources, the current account and available sign-in options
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
 * @summary Count each source's entries, and those mapped to other sources
 */
export const listSources = async (options?: Parameters<typeof generatedFetch>[1]): Promise<Sources> => {
  return generatedFetch<Sources>(getListSourcesUrl(), {
    ...options,
    method: "GET",
  });
};

export const getGetSubmissionUrl = (params: GetSubmissionParams) => {
  const normalizedParams = new URLSearchParams();

  Object.entries(params || {}).forEach(([key, value]) => {
    if (value !== undefined) {
      normalizedParams.append(key, value === null ? "null" : String(value));
    }
  });

  const stringifiedParams = normalizedParams.toString();

  return stringifiedParams.length > 0 ? `/api/submission?${stringifiedParams}` : `/api/submission`;
};

/**
 * @summary Compare the mappings that a submission changes
 */
export const getSubmission = async (
  params: GetSubmissionParams,
  options?: Parameters<typeof generatedFetch>[1],
): Promise<ChangeDetails[]> => {
  return generatedFetch<ChangeDetails[]>(getGetSubmissionUrl(params), {
    ...options,
    method: "GET",
  });
};

export const getManageSubmissionUrl = () => {
  return `/api/submission`;
};

/**
 * @summary Edit, withdraw or synchronize your pull request
 */
export const manageSubmission = async (
  manage: Manage,
  options?: Parameters<typeof generatedFetch>[1],
): Promise<void> => {
  return generatedFetch<void>(getManageSubmissionUrl(), {
    ...options,
    ...jsonRequestOptions("POST", manage, options?.headers),
  });
};

export const getListSubmissionsUrl = (params?: ListSubmissionsParams) => {
  const normalizedParams = new URLSearchParams();

  Object.entries(params || {}).forEach(([key, value]) => {
    if (value !== undefined) {
      normalizedParams.append(key, value === null ? "null" : String(value));
    }
  });

  const stringifiedParams = normalizedParams.toString();

  return stringifiedParams.length > 0 ? `/api/submissions?${stringifiedParams}` : `/api/submissions`;
};

/**
 * @summary List your submissions, or those that need a review
 */
export const listSubmissions = async (
  params?: ListSubmissionsParams,
  options?: Parameters<typeof generatedFetch>[1],
): Promise<Submissions> => {
  return generatedFetch<Submissions>(getListSubmissionsUrl(params), {
    ...options,
    method: "GET",
  });
};

export const getGetSuggestionUrl = (params: GetSuggestionParams) => {
  const normalizedParams = new URLSearchParams();

  Object.entries(params || {}).forEach(([key, value]) => {
    if (value !== undefined) {
      normalizedParams.append(key, value === null ? "null" : String(value));
    }
  });

  const stringifiedParams = normalizedParams.toString();

  return stringifiedParams.length > 0 ? `/api/suggestion?${stringifiedParams}` : `/api/suggestion`;
};

/**
 * @summary Compare two entries and the mappings suggested for them
 */
export const getSuggestion = async (
  params: GetSuggestionParams,
  options?: Parameters<typeof generatedFetch>[1],
): Promise<Suggestion> => {
  return generatedFetch<Suggestion>(getGetSuggestionUrl(params), {
    ...options,
    method: "GET",
  });
};

export const getListSuggestionsUrl = (params?: ListSuggestionsParams) => {
  const normalizedParams = new URLSearchParams();

  Object.entries(params || {}).forEach(([key, value]) => {
    if (value !== undefined) {
      normalizedParams.append(key, value === null ? "null" : String(value));
    }
  });

  const stringifiedParams = normalizedParams.toString();

  return stringifiedParams.length > 0 ? `/api/suggestions?${stringifiedParams}` : `/api/suggestions`;
};

/**
 * @summary Search the pairs of entries that discovery suggests to map
 */
export const listSuggestions = async (
  params?: ListSuggestionsParams,
  options?: Parameters<typeof generatedFetch>[1],
): Promise<Suggestions> => {
  return generatedFetch<Suggestions>(getListSuggestionsUrl(params), {
    ...options,
    method: "GET",
  });
};

export const getDecideSuggestionsUrl = () => {
  return `/api/suggestions`;
};

/**
 * @summary Accept suggestions into the draft or dismiss them
 */
export const decideSuggestions = async (
  suggestionDecision: SuggestionDecision,
  options?: Parameters<typeof generatedFetch>[1],
): Promise<void> => {
  return generatedFetch<void>(getDecideSuggestionsUrl(), {
    ...options,
    ...jsonRequestOptions("POST", suggestionDecision, options?.headers),
  });
};
