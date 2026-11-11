import adapter from "@sveltejs/adapter-static";
import { sveltekit } from "@sveltejs/kit/vite";
import tailwindcss from "@tailwindcss/vite";
import { defineConfig } from "vite";

const target = process.env.TRAKKIN_MAPPINGS_API_PROXY_TARGET ?? "http://127.0.0.1:8888";
const routes = ["/api", "/login", "/logout", "/auth", "/webhooks"];

function publicBase(): "" | `/${string}` {
  const publicUrl = process.env.TRAKKIN_MAPPINGS_WEB_PUBLIC_URL;
  if (!publicUrl) return "";
  const path = new URL(publicUrl).pathname.slice(1).replace(/\/$/, "");
  return path ? `/${path}` : "";
}

const base = publicBase();
const proxy = target ? Object.fromEntries(routes.map((path) => [base + path, target])) : undefined;

export default defineConfig({
  plugins: [
    tailwindcss(),
    sveltekit({
      adapter: adapter({ fallback: "index.html" }),
      paths: { base },
      alias: {
        $: "./src",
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
});
