import { defineConfig } from "vite";

const at = (path: string) => new URL(path, import.meta.url).pathname;
const native = process.env.NATIVE === "1";
export default defineConfig({
  root: at(".."),
  cacheDir: at(native ? "../node_modules/.vite-native" : "../node_modules/.vite"),
  resolve: { alias: { "@components": at(native ? "../../react-native/src/index.ts" : "../src/index.ts"), ...(native ? { "react-native": "react-native-web" } : {}), "@harborforclubs/client": at("../../client/src/index.ts"), "@harborforclubs/hooks": at("../../hooks/src/index.ts"), "./figtree.woff2": at("../../../crates/harbor-server/src/developer/figtree.woff2") }, dedupe: ["react", "react-dom"], ...(native ? { extensions: [".web.js", ".web.tsx", ".web.ts", ".mjs", ".js", ".ts", ".tsx", ".json"] } : {}) },
  ...(native ? { optimizeDeps: { rolldownOptions: { resolve: { extensions: [".web.js", ".mjs", ".js", ".json"] } } } } : {}),
  server: { host: "127.0.0.1", port: native ? 4622 : 4621, strictPort: true, fs: { allow: [at("../../..")] } },
});
