import { defineConfig } from "vite";

const at = (path: string) => new URL(path, import.meta.url).pathname;
export default defineConfig({
  root: at(".."),
  resolve: { alias: { "@harborforclubs/client": at("../../client/src/index.ts"), "@harborforclubs/hooks": at("../../hooks/src/index.ts"), "./figtree.woff2": at("../../../crates/harbor-server/src/developer/figtree.woff2") }, dedupe: ["react", "react-dom"] },
  server: { host: "127.0.0.1", port: 4621, strictPort: true, fs: { allow: [at("../../..")] } },
});
