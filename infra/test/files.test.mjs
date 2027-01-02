/**
 * Every place where the program reads, writes or deletes a file, with who runs it on AWS and the file it is about. A place that
 * is not in this list, and a right that is missing in the template, are found here and not by a club.
 *
 * To add a file: write the function that uses it in USES with the roles that run it and one such file, then run
 * `node --test infra/test/files.test.mjs`. It names each right that is missing in infra/lib/template.mjs.
 */
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { test } from "node:test";
import { build } from "../build.mjs";
import { may } from "../lib/may.mjs";
import { where } from "../lib/where.mjs";
import { functions, reached } from "./calls.mjs";

const t = build({ version: "v1.2.3", program: "a".repeat(64) });
const source = new URL("../../crates/harbor-server/src/", import.meta.url);

/** What a call takes at the store. */
const TAKES = {
  get: ["GetObject"], open: ["GetObject"], link: ["GetObject"], stored_at: ["GetObject"], list: ["ListBucket"], list_up_to: ["ListBucket"],
  put: ["PutObject"], put_new: ["PutObject"], put_to_send: ["PutObject"], put_file: ["PutObject"], upload: ["PutObject"],
  remove: ["DeleteObject"], keep: ["PutObject", "PutObjectRetention"], let_go: ["GetObject", "DeleteObjectVersion"],
};
const KEPT = /^(documents\/signed\/|seals\/)/;
const WEB = ["Api"], LATER = ["Worker"], BOTH = ["Api", "Worker"];
/** Never on AWS for one club: with many teams, in the demo, or where this program runs on a machine of its own. */
const ELSEWHERE = [];

/** The function, who runs it, and each file. An object gives each call files of its own. */
const USES = {
  "app.rs wake": [BOTH, "outgoing/wake-202601010000.json"],
  "app.rs queue": [BOTH, "jobs/1.json"],
  "app.rs bill_later": [LATER, "outgoing/later-1-202601010000.json"],
  "app.rs tidy": [LATER, "imports/1/0", "exports/1.zip"],
  "aws.rs worker": [LATER, "jobs/1.json"],
  "aws.rs migrate": [ELSEWHERE],
  "aws.rs keeper": [ELSEWHERE],
  "aws.rs relay": [["Relay"], "events/2026/01/01/00/1.ndjson"],
  "aws.rs courier": [["Courier"], { get: ["outgoing/1-1.json"], put: ["outgoing/wake-202601010000.json", "jobs/1.json"], remove: ["outgoing/1-1.json"], put_new: ["sent/1-1-1.mark"] }],
  "aws.rs tell": [["Courier"], "sent/1.json", "jobs/1.json"],
  "billing/on_record.rs look": [BOTH, "moves/by-itself/1.json"],
  "billing/on_record.rs read_beside": [BOTH, "moves/asked/1.json"],
  "billing/on_record.rs ask_beside": [BOTH, "moves/asked/1.json"],
  "billing/on_record.rs any": [BOTH, "moves/by-itself/"],
  "billing/on_record.rs put": [LATER, "moves/by-itself/1.json"],
  "billing/on_record.rs asks": [LATER, "moves/by-itself/1.json"],
  "billing/put_back.rs marks": [BOTH, "moves/asked/install.json"],
  "billing/put_back.rs mark": [BOTH, "moves/asked/install.json"],
  "billing/payments.rs send": [BOTH, "payments/asks/1.json"],
  "billing/payments.rs heard_file_until": [BOTH, "payments/answers/1.json"],
  "billing/payments.rs tell_until": [["Teller"], { get: ["payments/asks/1.json"], put_new: ["payments/begun/1", "payments/begun/1.end"], put: ["payments/answers/1.json", "jobs/1.json"], remove: ["payments/asks/1.json"] }],
  "billing/payments.rs closed": [["Teller"], "payments/begun/1.end"],
  "billing/provider/demo.rs kept": [["Teller"], "payments/demo/charges/1.json"],
  "billing/provider/demo.rs keep": [["Teller"], "payments/demo/charges/1.json"],
  "billing/provider/demo.rs paid_out": [["Teller"], "payments/demo/charges/1.json"],
  "billing/provider/demo.rs pay_page_state": [["Teller"], "payments/demo/closed/1"],
  "billing/provider/demo.rs pay_page_close": [["Teller"], "payments/demo/closed/1"],
  "billing/provider/mod.rs is_stopped": [["Teller"], { get: ["payments/stopped/1"], put: ["payments/asking/1/1"] }],
  "billing/provider/mod.rs round_over": [["Teller"], "payments/asking/1/1"],
  "billing/provider/mod.rs waits": [["Teller"], "payments/asking/1/1"],
  "billing/provider/mod.rs forget": [["Teller"], "payments/asking/1/1"],
  "billing/provider/mod.rs asked_for": [BOTH, "payments/asking/1/1", "payments/asks/1.json", "payments/answers/1.json"],
  "billing/provider/mod.rs stop": [BOTH, "payments/stopped/1"],
  // Only where this program asks the provider itself. In a bucket the note goes by itself after some days.
  "billing/provider/mod.rs over": [ELSEWHERE],
  "billing/provider/mod.rs keep_unread": [["Teller"], "notices/unread/1/1/1-1.json"],
  "billing/provider/mod.rs read_again": [["Teller"], { get: ["notices/unread/1/1/1-1.json"], list_up_to: ["notices/"], put: ["payments/asks/1.json", "notices/unread/1/seen"], remove: ["notices/unread/1/1/1-1.json"] }],
  "billing/provider/stripe.rs at_its_account": [["Teller"], "payments/begun/1.stripe.json"],
  "connectors/read.rs forget_part": [["Api", "Worker", "Reader"], "reading/partial/1.json"],
  "connectors/read.rs read": [["Reader"], "reading/partial/1.json"],
  "connectors/read.rs deliver": [["Reader"], "incoming/old/1/people.json"],
  "content/image.rs add_image": [WEB, "imports/images/1"],
  "content/image.rs receive_image": [ELSEWHERE],
  "content/image.rs finish_image": [WEB, { get: ["imports/images/1"], put: ["images/1/800"], remove: ["imports/images/1"] }],
  "content/image.rs picture": [WEB, "images/1/800"],
  "copy.rs write": [ELSEWHERE],
  "copy.rs manifest": [ELSEWHERE],
  "copy.rs read": [ELSEWHERE],
  "demo_desk.rs sign": [ELSEWHERE],
  "desk.rs set_photo": [WEB, "documents/photos/1"],
  "desk.rs picture": [WEB, "documents/photos/1"],
  "developer/mail.rs tell_way": [ELSEWHERE],
  "developer/mail.rs send_change": [ELSEWHERE],
  "developer/mail.rs send_code": [ELSEWHERE],
  "directory.rs ready": [["Directory"], "directory/public.json"],
  "directory.rs send": [WEB, "directory/requests/1.json"],
  "directory.rs answer_to": [WEB, "directory/answers/1.json"],
  "directory.rs forget_answer": [WEB, "directory/answers/1.json"],
  "directory.rs act": [["Directory"], "directory/answers/1.json"],
  "directory.rs act_on_file": [["Directory"], "directory/requests/1.json"],
  "directory.rs seal": [WEB, "directory/public.json"],
  "documents.rs stored": [BOTH, "documents/signed/1.pdf", "documents/letters/1.pdf", "documents/attachments/1"],
  "documents.rs attach": [WEB, "documents/attachments/1"],
  "documents.rs file_letters": [LATER, "documents/letters/1.pdf"],
  "events.rs publish": [BOTH, "events/2026/01/01/00/1.ndjson"],
  "export.rs run": [LATER, "exports/1.zip"],
  "export.rs link": [WEB, "exports/1.zip"],
  "export.rs download": [WEB, "exports/1.zip"],
  "imports.rs stored_folder": [LATER, "imports/1/0"],
  "imports.rs read_and_check": [LATER, "imports/1/0"],
  "imports.rs run_folder": [ELSEWHERE],
  "imports.rs create": [WEB, "imports/1/0"],
  "imports.rs receive": [ELSEWHERE],
  "keeping.rs sweep": [LATER, { let_go: ["documents/signed/1.pdf"], remove: ["documents/attachments/1"] }],
  "list_export.rs write_in": [LATER, "exports/1.csv"],
  "long_jobs.rs clear": [LATER, "exports/1.csv"],
  "long_jobs.rs link": [WEB, "exports/1.csv"],
  "long_jobs.rs file": [WEB, "exports/1.csv"],
  "long_jobs.rs remove": [WEB, "exports/1.csv"],
  "mail.rs send": [ELSEWHERE],
  "moves/connections.rs asked": [BOTH, "updates/status.json"],
  "moves/connections.rs want_address": [BOTH, "updates/requests/1.json"],
  "moves/feeds.rs ready": [ELSEWHERE],
  "moves/feeds.rs put": [ELSEWHERE],
  "moves/feeds.rs collect": [LATER, "incoming/old/1/ready.json"],
  "moves/feeds.rs take": [LATER, "imports/1/0"],
  "moves/turn.rs change_hands": [LATER, "moves/1/1.json"],
  "moves/turn.rs keep_files": [LATER, { get: ["imports/1/0"], put: ["moves/1/last-import/people.csv"] }],
  "reader/carry.rs send": [BOTH, "reading/to-deliver/1.json"],
  "reader/carry.rs reply_to": [BOTH, "reading/replies/1.json"],
  "reader/carry.rs forget": [BOTH, "reading/replies/1.json"],
  "reader/carry.rs carry_file": [["Carrier"], { get: ["reading/to-deliver/1.json"], put_new: ["reading/started/1", "reading/replies/1.json"], remove: ["reading/to-deliver/1.json"], put: ["jobs/1.json"] }],
  "reader/outside.rs ask": [["Reader"], "reading/public.json"],
  "reader/outside.rs act": [["Reader"], "reading/answers/1.json"],
  "reader/outside.rs act_on_file": [["Reader"], "reading/requests/1.json"],
  "reader/outside.rs act_in_the_demo": [ELSEWHERE],
  "reader/outside.rs deliver": [["Reader"], "incoming/old/1/people.json"],
  "reader/outside.rs send": [BOTH, "reading/requests/1.json"],
  "reader/outside.rs answer_to": [BOTH, "reading/answers/1.json"],
  "reader/outside.rs forget_answer": [BOTH, "reading/answers/1.json"],
  "reader/outside.rs seal": [WEB, "reading/public.json"],
  "reader/outside.rs seal_key": [WEB, "reading/public.json"],
  "reader/outside.rs seal_sign_in": [WEB, "reading/public.json"],
  "routing.rs left": [LATER, { get: ["sent/1-1-1.mark"], put_new: ["sent/1-1-1.mark"] }],
  "routing.rs hand_over": [LATER, "outgoing/1-1.json"],
  "routing.rs check_sender": [LATER, "outgoing/look-1.json"],
  "routing.rs take_word": [LATER, "sent/1.json"],
  "schedule/coach_card.rs photo": [WEB, "photos/1"],
  "schedule/instructors.rs photo": [WEB, "photos/1"],
  "schedule/instructors.rs set_photo": [WEB, "photos/1"],
  "seal.rs add": [LATER, "seals/1.json"],
  "seal.rs fits": [LATER, "seals/1.json"],
  "setup.rs ask_aws": [BOTH, "updates/requests/look.json"],
  "setup.rs look": [BOTH, "updates/install.json"],
  "signing.rs sign": [WEB, "documents/signed/1.pdf"],
  "updates.rs status": [WEB, "updates/status.json"],
  "updates.rs start": [WEB, "updates/requests/1.json"],
};

/** The same for the functions in Python. Their calls are named as AWS names them. */
const PYTHON = {
  "helper.py is_there": [["Helper"], "release:v1/harbor.zip"],
  "helper.py release": [["Helper"], "release:v1/harbor.zip"],
  "updater.py read": [["Updater"], "updates/status.json", "updates/seen.json"],
  "updater.py remember": [["Updater"], "updates/seen.json"],
  "updater.py write_status": [["Updater"], "updates/status.json"],
  "updater.py apply": [["Updater"], "release:v1/harbor.zip"],
  "updater.py look": [["Updater"], "updates/install.json"],
  "updater.py handler": [["Updater"], "updates/requests/1.json"],
  "mailer.py send": [ELSEWHERE],
};

/** Which calls each function makes, read from the program itself. */
function calls() {
  const found = {};
  const note = (place, call) => (found[place] ??= new Set()).add(call);
  for (const file of readdirSync(source, { recursive: true }).map((f) => f.replaceAll("\\", "/")).filter((f) => f.endsWith(".rs") && !f.startsWith("hosted/") && f !== "files.rs").sort()) {
    const whole = readFileSync(new URL(file, source), "utf8"), text = whole.split(/#\[cfg\(test\)\]\n(?:pub\S* )?mod tests/)[0];
    // `its` is a store in aws.rs and a list elsewhere.
    const store = file === "aws.rs" ? "files|its" : "files";
    for (const m of text.matchAll(new RegExp(`\\b(?:${store})\\s*\\.(${Object.keys(TAKES).join("|")})\\(`, "g"))) note(`${file} ${text.slice(0, m.index).match(/fn (\w+)/g).at(-1).slice(3)}`, m[1]);
  }
  for (const file of ["helper.py", "updater.py", "mailer.py"]) {
    const text = readFileSync(new URL(`../functions/${file}`, import.meta.url), "utf8");
    for (const m of text.matchAll(/\bs3\.(get|put|delete)_object\(/g)) note(`${file} ${text.slice(0, m.index).match(/^def (\w+)/gm).at(-1).slice(4)}`, { get: "get", put: "put", delete: "remove" }[m[1]]);
  }
  return found;
}

/** What one role may do in a club's own install, with the names of its stack filled in. */
const filled = (v) => JSON.parse(JSON.stringify(v, (_, x) => (x?.["Fn::Sub"] ? [x["Fn::Sub"]].flat()[0].replaceAll("${AWS::Partition}", "aws").replaceAll("${Stage}", "main").replaceAll("${Own}", "1") : x)));
const rights = (id) => ({ Statement: where(t.Resources[`${id}Role`].Properties.Policies, "HoldsOne", "IsForAClub").flatMap((p) => filled(p.PolicyDocument.Statement)) });
const bucket = (kind) => `arn:aws:s3:::harbor-main-${kind}-1`;

test("every place that uses a file is in this list, and nothing else is", () => {
  assert.deepEqual(Object.keys(calls()).sort(), Object.keys({ ...USES, ...PYTHON }).sort());
});

/** A request only comes here where the program does its later work itself, and on AWS the worker does that. */
const NOT_IN_A_REQUEST = ["list_export.rs write_in"];

test("whatever a request can come to names the role that answers requests", () => {
  const all = functions((file) => !file.startsWith("hosted/") && file !== "files.rs"), way = reached(all, Object.keys(all).filter((place) => all[place].asked)), wrong = Object.entries(USES).filter(([place, [roles]]) => way[place] && roles !== ELSEWHERE && !roles.includes("Api") && !NOT_IN_A_REQUEST.includes(place));
  assert.deepEqual(wrong.map(([place]) => `${place}: ${way[place]}`), []);
});

test("whoever uses a file on AWS may do so, by its role and by the limit of every role", () => {
  const missing = [], made = calls(), limit = { Statement: where(filled(t.Resources.Boundary.Properties.PolicyDocument.Statement), "HoldsOne", "IsForAClub") };
  for (const [place, [roles, ...files]] of Object.entries({ ...USES, ...PYTHON })) {
    for (const role of roles) for (const call of made[place] ?? []) {
      const about = typeof files[0] === "string" ? files : files[0]?.[call];
      assert.ok(about?.length, `${place}: which file does ${call} use?`);
      for (const file of about) for (const action of TAKES[call]) {
        const [kind, key] = file.includes(":") ? file.split(":") : [KEPT.test(file) ? "kept" : "files", file];
        const on = action === "ListBucket" ? bucket(kind) : `${bucket(kind)}/${key}`;
        for (const [who, rules] of [[role, rights(role)], ["The limit", limit]]) if (!may(rules, `s3:${action}`, on)) missing.push(`${who} lacks s3:${action} on ${file}, for ${place}`);
      }
    }
  }
  assert.deepEqual([...new Set(missing)].sort(), []);
});
