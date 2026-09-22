import { defineConfig } from "orval";

export default defineConfig({
  api: {
    input: "../target/openapi/mappings.openapi.json",
    output: {
      client: "fetch",
      mode: "single",
      target: process.env.TRAKKIN_MAPPINGS_API_GENERATION_TARGET ?? "./src/lib/api/generated/client.ts",
      urlEncodeParameters: true,
      override: {
        header: false,
        jsDoc: { filter: () => [] },
        mutator: { path: "./src/lib/api/client.ts", name: "generatedFetch" },
        fetch: { includeHttpResponseReturnType: false },
      },
    },
    hooks: { afterAllFilesWrite: "oxfmt" },
  },
});
