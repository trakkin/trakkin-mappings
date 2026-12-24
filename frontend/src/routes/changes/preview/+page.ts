import { isHttpError } from "@sveltejs/kit";
import { getErrorMessage } from "#/lib/api/client.ts";
import { previewDraft } from "#/lib/api/generated/client.ts";
import type { PageLoad } from "./$types";

export const load: PageLoad = async ({ fetch, url }) => {
  const file = url.searchParams.get("file");
  try {
    return { preview: await previewDraft({ file: file ? Number(file) : undefined }, { fetch }) };
  } catch (cause) {
    if (isHttpError(cause, 401)) throw cause;
    return { failure: getErrorMessage(cause) };
  }
};
