import type { PullStatus } from "#/lib/api/generated/client.ts";

export function pullUrl(repository: string, number: number) {
  return `https://github.com/${repository}/pull/${number}`;
}

export function statusLabel(status: PullStatus) {
  return status.replaceAll("_", " ");
}
