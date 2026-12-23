import type { MappingEditorSource } from "@trakkin/mapping-editor";
import { getErrorMessage } from "#/lib/api/client.ts";
import { editMapping, getPositions, pickEntries, type EditContext } from "#/lib/api/generated/client.ts";

async function request<T>(response: Promise<T>) {
  try {
    return await response;
  } catch (cause) {
    throw new Error(getErrorMessage(cause), { cause });
  }
}

export function composeSource(csrf: string, context: EditContext): MappingEditorSource {
  return {
    search: (q, signal) => request(pickEntries({ q }, { signal })),
    positions: (reference, target, cursor, signal) =>
      request(getPositions({ reference, target, cursor: cursor ?? undefined }, { signal })),
    check: async ({ text, form }, signal) => {
      const result = await request(editMapping({ action: "check", csrf, context, text, form }, { signal }));
      if (!result) throw new Error("The server did not return a check result.");
      return result;
    },
  };
}
