import type { ChipTone } from "@trakkin/svelte";
import {
  getSubmission,
  listSubmissions,
  type ChangeDetails,
  type PullStatus,
  type Submission,
} from "#/lib/api/generated/client.ts";
import { pageLimit } from "#/lib/state/pagination.ts";

export type OpenedSubmission = { submission: Submission; changes: ChangeDetails[] };

const statuses: Record<PullStatus, { label: string; tone: ChipTone }> = {
  opening: { label: "Not sent yet", tone: "warning" },
  open: { label: "Open", tone: "info" },
  approved: { label: "Approved", tone: "success" },
  changes_requested: { label: "Changes requested", tone: "warning" },
  changed: { label: "Changed on GitHub", tone: "warning" },
  closed: { label: "Closed", tone: "neutral" },
  merged: { label: "Merged", tone: "success" },
};

export function countChanges(count: number) {
  return `${count.toLocaleString()} ${count === 1 ? "change" : "changes"}`;
}

export function submissionStatus({ status, delivered }: Submission) {
  return statuses[isActive(status) && !delivered ? "opening" : status];
}

export function isActive(status: PullStatus) {
  return !["changed", "closed", "merged"].includes(status);
}

export function submissionTitle({ pull_number }: Submission) {
  return pull_number ? `Pull request #${pull_number}` : "New pull request";
}

export async function loadSubmissions(url: URL, fetch: typeof globalThis.fetch, review: boolean) {
  const limit = pageLimit(url, "submissions");
  const cursor = Number(url.searchParams.get("cursor")) || undefined;
  const id = Number(url.searchParams.get("selected"));
  const [{ submissions, next }, changes] = await Promise.all([
    listSubmissions({ review, cursor, limit }, { fetch }),
    id ? getSubmission({ id }, { fetch }) : undefined,
  ]);
  const submission = submissions.find((submission) => submission.id === id);
  const opened: OpenedSubmission | undefined = submission && changes && { submission, changes };
  return { limit, submissions, next, opened };
}
