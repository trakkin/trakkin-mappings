import type { GetComposerParams } from "$/lib/api/generated/client";

declare global {
  namespace App {
    interface PageState {
      compose?: GetComposerParams;
    }
  }
}

export {};
