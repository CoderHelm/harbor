import { execFileSync } from "node:child_process";

export const base = process.env.HARBOR_URL ?? "http://127.0.0.1:4600";
export const harbor = process.env.HARBOR_BIN ?? "../target/debug/harbor";

/** A link that signs a made-up member of staff in once. */
export const link = (email = "grace@example.com", name = "Grace Lin") => execFileSync(harbor, ["sign-in-link", email, "--name", name, "--url", base]).toString().match(/https?:\/\/\S+/)![0];
