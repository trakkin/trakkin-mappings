import type { Change, ChangedMapping, Day } from "#/lib/api/generated/client.ts";

export type View = { change: Change | "entries"; sources?: string; offset: number };

export type Request = View & { change: Change; limit: number };

export type Loaded = { request: Request; mappings: ChangedMapping[]; failure?: string };

export function countMappings({ mappings }: Day, change: Change, sources?: string) {
  return mappings
    .filter((changes) => !sources || changes.sources === sources)
    .reduce((total, changes) => total + changes[change], 0);
}
