import adapter from "@sveltejs/adapter-static";
import { sveltekit } from "@sveltejs/kit/vite";
import tailwindcss from "@tailwindcss/vite";
import { defineConfig } from "vite";

const target = process.env.TRAKKIN_MAPPINGS_API_PROXY_TARGET ?? "http://127.0.0.1:8888";
const routes = ["/api", "/login", "/logout", "/auth", "/webhooks"];

function developmentBase(): "" | `/${string}` {
  const publicUrl = process.env.TRAKKIN_MAPPINGS_WEB_PUBLIC_URL;
  if (!publicUrl) return "";
  const path = new URL(publicUrl).pathname.slice(1).replace(/\/$/, "");
  return path ? `/${path}` : "";
}

export default defineConfig(({ command, mode }) => {
  const base = command === "build" && mode !== "preview" ? "/__TRAKKIN_BASE__" : developmentBase();
  const proxy = target ? Object.fromEntries(routes.map((path) => [base + path, target])) : undefined;

  return {
    plugins: [
      tailwindcss(),
      sveltekit({
        adapter: adapter({ fallback: "index.html", pages: mode === "preview" ? ".svelte-kit/preview" : "build" }),
        paths: { base },
        alias: {
          $: "./src",
          $tests: "./tests",
        },
        typescript: {
          config: (config) => {
            config.compilerOptions.paths["$/*"].push("./types/src/*");
            config.include.push("../*.config.ts");
          },
        },
        compilerOptions: {
          runes: ({ filename }) => (filename.split(/[/\\]/).includes("node_modules") ? undefined : true),
        },
        csp: {
          mode: "hash",
          directives: {
            "default-src": ["self"],
            "script-src": ["self"],
            "style-src": ["self", "unsafe-inline"],
            "img-src": ["self", "https:", "data:"],
            "object-src": ["none"],
          },
        },
      }),
    ],
    build: { assetsInlineLimit: 0, license: { fileName: "licenses.txt" } },
    server: { proxy },
    preview: { host: "0.0.0.0", port: 5173 },
  };
});
