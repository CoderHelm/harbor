import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";
import office from "./vite.config";

/** The pages at the members' address, built apart so that a member never loads the back office. */
export default defineConfig({
  root: "for-members",
  publicDir: false,
  plugins: [react()],
  define: { "import.meta.env.VITE_US": '"Your club"' },
  build: { ...office.build, outDir: "../dist/for-members", emptyOutDir: true },
});
