import Database from "@lucide/svelte/icons/database";
import GitPullRequest from "@lucide/svelte/icons/git-pull-request";
import RefreshCw from "@lucide/svelte/icons/refresh-cw";
import Sparkles from "@lucide/svelte/icons/sparkles";
import type { ChipTone, IconComponent } from "@trakkin/svelte";
import { Job, type Origin, type Run, type Status } from "#/lib/api/generated/client.ts";

export const jobTypes: Record<Job, { label: string; description: string; icon: IconComponent }> = {
  sync: {
    label: "Sync and index sources",
    description: "Fetch catalog changes and make them searchable.",
    icon: RefreshCw,
  },
  index: {
    label: "Index saved records",
    description: "Refresh the search index from local records.",
    icon: Database,
  },
  corpus: {
    label: "Update corpus",
    description: "Index the latest reviewed mappings from the repository.",
    icon: GitPullRequest,
  },
  discovery: {
    label: "Propose mappings",
    description: "Save suggestions in Contribute for review before publication.",
    icon: Sparkles,
  },
};

export const jobTypeItems = Object.values(Job).map((value) => ({ value, label: jobTypes[value].label }));

export const statuses: Record<Status, { label: string; tone: ChipTone }> = {
  queued: { label: "Queued", tone: "warning" },
  running: { label: "Running", tone: "accent" },
  finalizing: { label: "Finishing", tone: "accent" },
  cancelling: { label: "Cancelling", tone: "warning" },
  cancelled: { label: "Cancelled", tone: "neutral" },
  succeeded: { label: "Succeeded", tone: "success" },
  failed: { label: "Failed", tone: "danger" },
};

export const origins: Record<Origin, string> = {
  admin: "Started by an administrator",
  cli: "Started from the command line",
  schedule: "Started on schedule",
  startup: "Started with the server",
};

export function jobTitle({ job, source }: Run) {
  return source ? `${jobTypes[job].label} \u00b7 ${source}` : jobTypes[job].label;
}
