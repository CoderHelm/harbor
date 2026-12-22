// The same tests as an iPhone and as an Android phone.
const phone = (platform) => ({
  displayName: platform,
  preset: "@react-native/jest-preset",
  haste: { defaultPlatform: platform, platforms: ["android", "ios", "native"] },
  testMatch: ["<rootDir>/test/*.test.tsx"],
  setupFiles: ["<rootDir>/test/setup.cjs"],
  transform: { "^.+\\.(js|ts|tsx|mjs)$": ["babel-jest", { configFile: false, presets: ["module:@react-native/babel-preset"] }] },
  transformIgnorePatterns: ["node_modules/(?!((jest-)?react-native|@react-native(-community)?|@harborforclubs|uqr|openapi-fetch|test-renderer)/)"],
  moduleNameMapper: {
    "^@harborforclubs/client$": "<rootDir>/../client/src/index.ts",
    "^@harborforclubs/hooks$": "<rootDir>/../hooks/src/index.ts",
    "^(\\.{1,2}/.*)\\.tsx?$": "$1",
  },
});
module.exports = { projects: [phone("ios"), phone("android")] };
