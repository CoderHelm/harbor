import { execFile, spawnSync } from "node:child_process";

/** Runs the AWS CLI with the person's own sign-in. Arguments are never put through a shell. */
export function aws(args, { region } = {}) {
  return new Promise((done, fail) => {
    const all = [...args, ...(region ? ["--region", region] : []), "--output", "json"];
    execFile("aws", all, { maxBuffer: 32 * 1024 * 1024, env: { ...process.env, AWS_PAGER: "" } }, (error, out, err) => {
      if (error?.code === "ENOENT") return fail(new Error("The AWS CLI is not installed. Get version 2 from https://docs.aws.amazon.com/cli/latest/userguide/getting-started-install.html"));
      if (error) return fail(new Error(err.trim() || error.message));
      try { done(out.trim() ? JSON.parse(out) : {}); } catch { done(out); }
    });
  });
}

/** For commands that talk to the person, such as a browser sign-in. */
export const awsInTerminal = (args) => spawnSync("aws", args, { stdio: "inherit" }).status === 0;
