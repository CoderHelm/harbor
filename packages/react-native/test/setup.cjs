// The tests make real signatures, as a phone's own keys do.
const { webcrypto } = require("node:crypto");
if (!globalThis.crypto?.subtle) Object.defineProperty(globalThis, "crypto", { value: webcrypto, configurable: true });
