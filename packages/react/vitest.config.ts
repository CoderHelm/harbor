import { createRequire } from "node:module";
import { dirname } from "node:path";
import { defineConfig } from "vitest/config";

// The same tests on both versions of React that the package says it works with.
const old = process.env.REACT === "18" ? createRequire(new URL("../react-18/", import.meta.url)) : null;
const at = (name: string) => dirname((old as NodeRequire).resolve(`${name}/package.json`));

export default defineConfig({
  resolve: { alias: [
    { find: "@harborforclubs/client", replacement: new URL("../client/src/index.ts", import.meta.url).pathname },
    { find: "@harborforclubs/hooks", replacement: new URL("../hooks/src/index.ts", import.meta.url).pathname },
    ...(old ? [{ find: /^react(?=\/|$)/, replacement: at("react") }, { find: /^react-dom(?=\/|$)/, replacement: at("react-dom") },
      // Its other build finds React by itself, and would find the wrong one.
      { find: "@testing-library/react", replacement: "@testing-library/react/dist/@testing-library/react.esm.js" },
    ] : []),
  ] },
  // Some of these wait for a request to be looked at again, which takes seconds.
  test: { testTimeout: 30_000, environment: "jsdom", environmentOptions: { jsdom: { url: "https://www.example.com/account" } }, server: { deps: { inline: [/@testing-library/] } }, include: ["test/*.test.tsx"] },
});
