import { resolve } from "$app/paths";
import { error, isHttpError } from "@sveltejs/kit";

type RequestOptions = RequestInit & { fetch?: typeof fetch };

const prefix = resolve("").slice(0, -1);
const fallback = "The request failed. Try again.";

export async function generatedFetch<T>(url: string, options: RequestOptions = {}): Promise<T> {
  const { fetch: request = fetch, ...init } = options;
  const response = await request(prefix + url, init);
  const mediaType = response.headers.get("content-type")?.split(";", 1)[0].trim().toLowerCase();
  const isJson = mediaType === "application/json" || Boolean(mediaType?.endsWith("+json"));
  if (!response.ok) {
    if (mediaType === "text/plain") error(response.status, (await response.text()) || fallback);
    if (isJson) {
      const body: unknown = await response.json().catch(() => null);
      if (body && typeof body === "object" && "message" in body && typeof body.message === "string") {
        error(response.status, body.message || fallback);
      }
    }
    error(response.status, fallback);
  }
  if (response.status === 204 || (response.status === 202 && !isJson)) return undefined as T;
  return response.json();
}

export function getErrorMessage(cause: unknown) {
  if (isHttpError(cause)) return cause.body.message;
  return cause instanceof Error ? cause.message : fallback;
}
