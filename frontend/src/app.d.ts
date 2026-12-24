import type { GetComposerParams, Session } from "#/lib/api/generated/client.ts";

declare global {
  namespace App {
    interface PageData extends Session {}

    interface PageState {
      compose?: GetComposerParams;
      saved?: boolean;
    }
  }
}

export {};
