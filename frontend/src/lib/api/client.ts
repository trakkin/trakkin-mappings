import { resolve } from "$app/paths";
import { error, isHttpError } from "@sveltejs/kit";

type RequestOptions = RequestInit & { fetch?: typeof fetch };

const prefix = resolve("/").slice(0, -1);
const fallback = "The request failed. Try again.";

export async function generatedFetch<T>(url: string, options: RequestOptions = {}): Promise<T> {
  const { fetch: request = fetch, ...init } = options;
  const response = await request(prefix + url, init);
  if (!response.ok) {
    const type = response.headers.get("content-type") ?? "";
    if (type.startsWith("text/plain")) error(response.status, (await response.text()) || fallback);
    if (type.startsWith("application/json")) {
      const body: unknown = await response.json().catch(() => null);
      if (body && typeof body === "object" && "message" in body && typeof body.message === "string") {
        error(response.status, body.message || fallback);
      }
    }
    error(response.status, fallback);
  }
  if (response.status === 204 || (response.status === 202 && !response.headers.get("content-type")?.includes("json")))
    return undefined as T;
  return response.json();
}

export function getErrorMessage(cause: unknown) {
  if (isHttpError(cause)) return cause.body.message;
  return cause instanceof Error ? cause.message : fallback;
}
