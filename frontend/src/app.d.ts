import type { GetComposerParams } from "#/lib/api/generated/client.ts";

declare global {
  namespace App {
    interface PageState {
      compose?: GetComposerParams;
    }
  }
}

export {};
