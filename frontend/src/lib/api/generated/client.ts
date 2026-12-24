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

export type Change = (typeof Change)[keyof typeof Change];

export const Change = {
  added: "added",
  updated: "updated",
  removed: "removed",
} as const;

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

export interface ChangeRow {
  action: string;
  after: string | null;
  before: string | null;
  content: RowContent;
  href: string;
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
  detail: string;
  entry: Entry;
  key: string;
  pair: Pair;
  relation: string;
  removed: string[];
}

export interface SourceLabel {
  icon_url: string | null;
  name: string;
}

export type ChangelogSources = { [key: string]: SourceLabel };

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
  sources: ChangelogSources;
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

export interface Contribution {
  delivered: boolean;
  edits: number;
  id: number;
  pull_number: number | null;
  repository: string;
  status: PullStatus;
  version: number;
}

export interface Revision {
  id: number;
  pull_number: number;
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

export interface PatchPreview {
  agreement: Agreement | null;
  author_email: string;
  base_branch: string;
  diff: PatchDiff;
  repository: string;
  revision: string;
  token: string;
}

export interface Changes {
  back: string;
  contributions: Contribution[];
  draft_count: number;
  drafts: ChangeRow[];
  editing: Revision | null;
  error: string | null;
  findings: string[];
  next: string | null;
  preview: PatchPreview | null;
  selected: number | null;
  show_submitted: boolean;
  version: number;
}

export interface Row {
  content: RowContent;
  detail: string;
  href: string;
  key: string;
}

export interface Comparison {
  labels: [string, string, string][];
  mappings: Row[];
}

export interface ComposeQuery {
  counterpart?: string | null;
  edit?: string | null;
  negative?: boolean | null;
  root?: string | null;
  staged?: string | null;
  suggestion?: string | null;
}

export interface EditContext {
  expected: string | null;
  original: string | null;
  staged: string | null;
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
  detail: string;
  image: string | null;
  link: string | null;
  parts: MappingPart[];
  reference: string;
  title: string;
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

export type Context = (typeof Context)[keyof typeof Context];

export const Context = {
  mappings: "mappings",
  catalog: "catalog",
} as const;

export type ContributionAction = (typeof ContributionAction)[keyof typeof ContributionAction];

export const ContributionAction = {
  edit: "edit",
  cancel: "cancel",
  withdraw: "withdraw",
  refresh: "refresh",
  retry: "retry",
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
  edit: ComposeQuery | null;
  label: string;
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
  warnings: string[];
}

export interface Description {
  arity: Arity;
  hint?: string | null;
  label: string;
  suggest: boolean;
}

export interface DraftItem {
  expected?: string | null;
  findings?: string[];
  key: string;
  original?: string | null;
  proposal?: string | null;
  text?: string | null;
}

export type EditAction = (typeof EditAction)[keyof typeof EditAction];

export const EditAction = {
  check: "check",
  stage: "stage",
  remove: "remove",
} as const;

export interface Edit {
  action: EditAction;
  context: EditContext;
  csrf: string;
  form?: StatementForm | null;
  text?: string;
}

export interface Entity {
  children: Row[] | null;
  compose: ComposeQuery | null;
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

export type Kind = (typeof Kind)[keyof typeof Kind];

export const Kind = {
  text: "text",
  integer: "integer",
  number: "number",
} as const;

export interface Field {
  group: string;
  kind: Kind;
  label: string;
  name: string;
  operators: string[];
  options: [string, string][];
  restricted: boolean;
}

export interface Limits {
  bytes: number;
  fields: number;
  values: number;
}

export type SearchHintsOperators = { [key: string]: Description };

export interface SearchHints {
  fields: Field[];
  limits: Limits;
  operators: SearchHintsOperators;
}

export interface Explore {
  back: string;
  context: Context;
  coverage: ExploreCoverage;
  error: string | null;
  inspector: Inspector;
  next: string | null;
  rows: Row[];
  search_hints: SearchHints;
  selected: string;
  total: number | null;
  visible: string | null;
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

export interface Manage {
  action: ContributionAction;
  csrf: string;
  id: number;
  version: number;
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
  detail: string;
  label: string;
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

export interface Problem {
  message: string;
}

export type Queue = (typeof Queue)[keyof typeof Queue];

export const Queue = {
  suggestions: "suggestions",
  unmapped: "unmapped",
} as const;

export interface Remove {
  csrf: string;
  key: string;
  version: number;
}

export interface Review {
  acceptable: boolean;
  back: string;
  capacity: number;
  draft_version: number;
  edit: ComposeQuery | null;
  entity: Entity | null;
  evidence: string[];
  kind: Queue;
  negative: ComposeQuery | null;
  next: string | null;
  preview: Comparison | null;
  previous: string | null;
  rows: Row[];
  search_hints: SearchHints;
  selectable: string[];
  selected: string;
  skip: string | null;
  statuses: string[];
  view: Correspondence | null;
}

export interface SessionAccount {
  can_administer: boolean;
  can_review: boolean;
  csrf: string;
  id: number;
  login: string;
}

export interface Session {
  account: SessionAccount | null;
  runner: string | null;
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

export type SubmissionOriginals = { [key: string]: string };

export interface Submission {
  edits: DraftItem[];
  id: number;
  login: string;
  originals: SubmissionOriginals;
  pull_number: number;
  repository: string;
  revision: string;
  status: PullStatus;
}

export interface Submit {
  accepted_agreement?: string | null;
  csrf: string;
  direct: boolean;
  preview: string;
  version: number;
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

export type GetChangesParams = {
  preview?: boolean;
  submitted?: boolean;
  page?: number;
  cursor?: number;
  limit?: number;
  file?: number;
  change?: string;
};

export type GetSubmissionParams = {
  after?: number;
};

export type GetComposerParams = {
  edit?: string;
  staged?: string;
  root?: string;
  counterpart?: string;
  suggestion?: string;
  negative?: boolean;
};

export type GetPositionsParams = {
  reference: string;
  target: string;
  cursor?: string;
};

export type GetQueueParams = {
  queue?: Queue;
  q?: string;
  filter?: string;
  cursor?: string;
  item?: string;
  revision?: string;
  limit?: number;
  structure?: boolean;
};

export type GetEntityParams = {
  q?: string;
  filter?: string;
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
  filter?: string;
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
  filter?: string;
  context?: Context;
  cursor?: string;
  revision?: string;
  limit?: number;
  offset?: number;
  reference?: string;
  structure?: boolean;
};

export type PickEntriesParams = {
  q: string;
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

export const getGetChangesUrl = (params?: GetChangesParams) => {
  const normalizedParams = new URLSearchParams();

  Object.entries(params || {}).forEach(([key, value]) => {
    if (value !== undefined) {
      normalizedParams.append(key, value === null ? "null" : String(value));
    }
  });

  const stringifiedParams = normalizedParams.toString();

  return stringifiedParams.length > 0 ? `/api/changes?${stringifiedParams}` : `/api/changes`;
};

/**
 * @summary List staged edits, preview a patch or view submitted contributions
 */
export const getChanges = async (
  params?: GetChangesParams,
  options?: Parameters<typeof generatedFetch>[1],
): Promise<Changes> => {
  return generatedFetch<Changes>(getGetChangesUrl(params), {
    ...options,
    method: "GET",
  });
};

export const getManageContributionUrl = () => {
  return `/api/changes/manage`;
};

/**
 * @summary Edit, withdraw or synchronize your GitHub pull request
 */
export const manageContribution = async (
  manage: Manage,
  options?: Parameters<typeof generatedFetch>[1],
): Promise<void> => {
  return generatedFetch<void>(getManageContributionUrl(), {
    ...options,
    ...jsonRequestOptions("POST", manage, options?.headers),
  });
};

export const getUnstageMappingUrl = () => {
  return `/api/changes/remove`;
};

/**
 * @summary Remove one edit from the current draft
 */
export const unstageMapping = async (remove: Remove, options?: Parameters<typeof generatedFetch>[1]): Promise<void> => {
  return generatedFetch<void>(getUnstageMappingUrl(), {
    ...options,
    ...jsonRequestOptions("POST", remove, options?.headers),
  });
};

export const getGetSubmissionUrl = (params?: GetSubmissionParams) => {
  const normalizedParams = new URLSearchParams();

  Object.entries(params || {}).forEach(([key, value]) => {
    if (value !== undefined) {
      normalizedParams.append(key, value === null ? "null" : String(value));
    }
  });

  const stringifiedParams = normalizedParams.toString();

  return stringifiedParams.length > 0 ? `/api/changes/review?${stringifiedParams}` : `/api/changes/review`;
};

/**
 * @summary Get the next contribution awaiting review
 */
export const getSubmission = async (
  params?: GetSubmissionParams,
  options?: Parameters<typeof generatedFetch>[1],
): Promise<Submission | null> => {
  return generatedFetch<Submission | null>(getGetSubmissionUrl(params), {
    ...options,
    method: "GET",
  });
};

export const getSubmitDraftUrl = () => {
  return `/api/changes/submit`;
};

/**
 * @summary Submit a pull request or publish the preview directly as an administrator
 */
export const submitDraft = async (submit: Submit, options?: Parameters<typeof generatedFetch>[1]): Promise<void> => {
  return generatedFetch<void>(getSubmitDraftUrl(), {
    ...options,
    ...jsonRequestOptions("POST", submit, options?.headers),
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
 * @summary Open a draft, suggestion or reviewed mapping for editing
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
 * @summary Check a mapping, or stage an edit or removal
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

export const getGetQueueUrl = (params?: GetQueueParams) => {
  const normalizedParams = new URLSearchParams();

  Object.entries(params || {}).forEach(([key, value]) => {
    if (value !== undefined) {
      normalizedParams.append(key, value === null ? "null" : String(value));
    }
  });

  const stringifiedParams = normalizedParams.toString();

  return stringifiedParams.length > 0 ? `/api/contribute?${stringifiedParams}` : `/api/contribute`;
};

/**
 * @summary Browse suggestions and entries without a direct mapping
 */
export const getQueue = async (
  params?: GetQueueParams,
  options?: Parameters<typeof generatedFetch>[1],
): Promise<Review> => {
  return generatedFetch<Review>(getGetQueueUrl(params), {
    ...options,
    method: "GET",
  });
};

export const getDecideSuggestionUrl = () => {
  return `/api/contribute`;
};

/**
 * @summary Stage selected suggestions or dismiss one suggestion
 */
export const decideSuggestion = async (
  suggestionDecision: SuggestionDecision,
  options?: Parameters<typeof generatedFetch>[1],
): Promise<void> => {
  return generatedFetch<void>(getDecideSuggestionUrl(), {
    ...options,
    ...jsonRequestOptions("POST", suggestionDecision, options?.headers),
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
