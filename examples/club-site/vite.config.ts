import react from "@vitejs/plugin-react";
import { defineConfig, loadEnv } from "vite";

const pages = ["index", "classes", "join", "account", "own", "plain"];
const port = { host: "127.0.0.1", port: 4620, strictPort: true };

export default defineConfig(({ mode }) => {
  const harbor = loadEnv(mode, process.cwd()).VITE_HARBOR_URL ?? "http://127.0.0.1:4600";
  // As strict as a content policy gets: nothing written into the page, and only two places to talk to.
  // Whatever serves the built site has to send this header itself. A browser ignores frame-ancestors in the page.
  const policy = `default-src 'none'; script-src 'self' ${harbor}; style-src 'self'; font-src 'self'; img-src 'self'; connect-src 'self' ${harbor}; base-uri 'none'; form-action 'self'; frame-ancestors 'none'`;
  return {
    plugins: [react(), { name: "harbor-address", transformIndexHtml: (html: string) => html.replaceAll("HARBOR_URL", harbor) }],
    resolve: { dedupe: ["react", "react-dom"] },
    build: { target: "es2023", assetsInlineLimit: 0, modulePreload: { polyfill: false }, rollupOptions: { input: Object.fromEntries(pages.map((p) => [p, `${p}.html`])) } },
    server: port,
    preview: { ...port, headers: { "content-security-policy": policy } },
  };
});
