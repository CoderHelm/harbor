import { keepPreviousData, useInfiniteQuery } from "@tanstack/react-query";
import { useState } from "react";
import { Link } from "react-router";
import api, { ask, type Schemas } from "../api";
import { clock, count, date, dayOf, local, many, moment, money, today } from "../format";
import { useAddress } from "./content/data";
import { moneyDetail, moneyWords } from "./billing/words";
import { detail, done } from "./settings/words";
import { Addresses, Empty, Failed, Loading, More, Page, Tick } from "../ui";
import { scheduleWords } from "./schedule/words";

type AuditEntry = Schemas["AuditEntry"];
const fields: Record<string, string> = { first_name: "first name", last_name: "last name", preferred_name: "preferred name", birth_date: "birth date", category: "category", home_club: "home club" };
const show = (field: string, v: unknown) => (v == null ? "empty" : field === "birth_date" ? date(String(v)) : String(v));

const owing = (a: Record<string, number | string>) => (a.amount_minor == null ? `"${a.in_the_file}"` : `${money(Math.abs(Number(a.amount_minor)), String(a.currency))} ${Number(a.amount_minor) < 0 ? "in credit" : "owed"}`);

function sentence(e: AuditEntry, own?: boolean) {
  const after = (e.after ?? {}) as Record<string, number | string>;
  switch (e.action) {
    case "person.created": return "Added";
    case "person.updated": return "Changed";
    case "entry.without_answer": return own ? "Let in without an answer from the other system" : "Let in without an answer from the other system:";
    case "person.adult_said": return `${after.adult_said == null ? "Took back whether they are an adult" : after.adult_said ? "Said they are an adult" : "Said they are a child"}. ${after.reason}${own ? "" : ":"}`;
    case "note.added": return "Wrote a note about";
    case "session.started": return "Signed in";
    case "entry_code.shown": return own ? "Showed their door code" : "Showed the door code of";
    case "member.signed_in": return own ? "Signed in" : "Member sign-in:";
    case "member.hand_over_refused": return `Did not sign in a phone from the current system, because ${after.reason}`;
    case "hand_over.switched_on": return `Let members of ${after.system} sign in with its app at ${after.address}`;
    case "hand_over.switched_off": return `Stopped members of ${after.system} from signing in with its app. Signed out: ${count(Number((e.before as Record<string, unknown> | null)?.signed_in ?? 0))}`;
    case "hand_over.paused": return `Members of ${after.system} sign in by email for ${after.minutes} minutes, because it did not know ${after.refused} sign-ins in a row`;
    case "hand_over.changed": return `Changed where the members' app of ${after.system} is asked to ${after.address}`;
    case "member.signed_out": return own ? "Signed out" : "Member sign-out:";
    case "member.sign_in_refused": return own ? `Refused a sign-in as them, because ${after.reason}` : `Refused a sign-in, because ${after.reason}:`;
    case "member.sign_in_reused": return own ? "Signed out, because somebody else had a copy of the sign-in" : "Signed out, because somebody else had a copy of the sign-in:";
    case "member.signed_out_everywhere": return own ? "Signed out everywhere" : "Signed out everywhere:";
    case "member.passkey_added": return own ? "Added a passkey" : "Passkey added:";
    case "member.passkey_removed": return own ? "Removed a passkey" : "Passkey removed:";
    case "member.password_set": return own ? "Set a password" : "Password set:";
    case "member.password_removed": return own ? "Removed the password" : "Password removed:";
    case "member.account_linked": return own ? "Linked another account to sign in with" : "Account linked to sign in with:";
    case "member.account_unlinked": return own ? "Unlinked an account" : "Account unlinked:";
    case "member.app_allowed": return own ? "Let another company's app in" : "Let another company's app in:";
    case "member.app_refused": return own ? `Did not let ${after.app} in` : `Did not let ${after.app} in:`;
    case "member.app_ended": return own ? "Stopped another company's app" : "Stopped another company's app:";
    case "person.email_objected": return own ? "Said the new email is not theirs" : "Said the new email is not theirs:";
    case "person.email_settled": return `Settled which email is right. ${after.reason}${own ? "" : ":"}`;
    case "import.started": return "Sent files to move in";
    case "import.same_membership": return `Said that memberships ${after.number} and ${after.other} are the same one`;
    case "import.membership_allowed": return after.other ? `Let in membership ${after.number}, a second one beside ${after.other}` : `Let in membership ${after.number}, which Harbor charges for`;
    case "import.change_allowed": return "Said that Harbor may charge what the files changed";
    case "import.allowed": return "Looked at files a program sent, and loaded them";
    case "import.finished": return `Moved data in: ${count(Number(after.created ?? 0))} new, ${count(Number(after.updated ?? 0))} changed, ${count(Number(after.refused ?? 0))} refused`;
    case "import.balance_entered": return `Entered a balance by hand that did not come in: ${owing(after)}`;
    case "import.balance_left_out": return `Left out a balance that did not come in: ${owing(after)}`;
    case "import.balance_to_correct": return `Said that a balance is to be loaded again: ${owing(after)}`;
    case "export.started": return "Made a copy of everything";
    case "export.stands_still": return "Could not make a copy that was asked for";
    case "export.fetched": return "Downloaded a copy of everything";
    case "payment_methods.fetched": return `Downloaded the cards and bank accounts on file at ${after.name}: ${count(Number(after.count ?? 0))} rows`;
    case "cards_to_move.fetched": return `Downloaded the list of cards to move from ${after.name}: ${count(Number(after.count ?? 0))} rows`;
    case "payroll.fetched": return `Downloaded the payroll of ${after.name}, ${date(String(after.from))} to ${date(String(after.to))}: ${count(Number(after.count ?? 0))} rows`;
    case "list.exported": return `Exported ${after.name}: ${count(Number(after.count ?? 0))} rows`;
    case "move.list_fetched": {
      const files: Record<string, string> = {
        payers: "the payers to stop in the old system", "shared bills": "the bills that several payers share", billed: "the bills from Harbor",
        changes: "the changes to enter in the old system", "changed files": "the changed rows as files",
      };
      return `Downloaded ${files[String(after.file)] ?? "a list of a move"}${after.count == null ? "" : `: ${many(Number(after.count), "row")}`}`;
    }
    case "view.saved": return `Saved the view ${after.name}`;
    case "view.changed": return `Changed the view ${after.name}`;
    case "view.removed": return `Removed the view ${(e.before as { name?: string } | null)?.name ?? ""}`;
    case "job.removed": return `Took ${(e.before as { name?: string } | null)?.name ?? "something"} off their running work`;
    case "update.asked": return `Asked for the update to ${after.version}`;
    case "clock.put_right": return `Kept ${many(Number(after.moved ?? 0), "class or other plan", "classes and other plans")} at the same hour after a time zone changed${Number(after.stay ?? 0) ? `. ${many(Number(after.stay), "plan")} could not be moved` : ""}`;
    case "setup.left": return "Left a step of the setup for later";
    case "setup.taken_up": return "Took up a step of the setup again";
    case "content.started": return "Began a draft of";
    case "content.draft_started": return "Began a change to";
    case "content.draft_changed": return "Went on writing";
    case "content.draft_dropped": return "Threw away the draft of";
    case "content.review_asked": return "Asked for a review of";
    case "content.approved": return "Approved";
    case "content.sent_back": return "Sent back";
    case "content.published": return "Published";
    case "content.taken_away": return "Took away";
    case "content.called_off": return "Called off";
    case "content.brought_back": return `Brought back version ${after.number} of`;
    case "release.started": return "Began the release";
    case "release.changed": return "Changed the release";
    case "release.published": return "Published the release";
    case "price.taken_from_members": return "Wrote a draft price for";
    case "prices.published_together": return `Published ${many(Number(after.count ?? 0), "price")} for new members`;
    case "image.added": return "Added the image";
    case "image.described": return "Changed the words for an image";
    case "membership.joined": return `Sold ${after.plan ?? "a membership"} to`;
    case "membership.changed": return "Changed the membership of";
    case "membership.exception_asked": return "Asked for an exception for";
    case "membership.exception_answered": return `${after.approved ? "Approved" : "Refused"} an exception for`;
    case "membership.change_undone": return "Took back a change for";
    case "membership.state_changed": return `Membership ${String(after.state) === "frozen" ? "frozen" : after.state === "ended" ? "ended" : "active"} for`;
    case "price_increase.drafted": return `Prepared a price increase for ${after.plan}`;
    case "price_increase.committed": return `Planned a price increase on ${after.plan} for ${count(Number(after.count ?? 0))} members`;
    case "price_increase.stands_still": return "Could not come to the end of a price increase";
    case "price_increase.gone_on": return `Went on with the price increase on ${after.plan}`;
    case "price_increase.dropped": return `Dropped a price increase for ${after.plan}`;
    case "price_increase.left_out": return "Left a member out of a price increase";
    case "price_increase.put_back": return "Put a member back into a price increase";
    default: {
      const said = done(e) ?? moneyWords(e, own);
      if (said) return said;
      const words = scheduleWords(e.action, after, (e.before ?? {}) as Record<string, unknown>, !!e.person_id && !own);
      return words ? words[0]!.toUpperCase() + words.slice(1) : typeof after.title === "string" ? after.title : plainly(e.action);
    }
  }
}

/** An action nobody has written words for yet: "machine.code_made" reads "Machine code made". */
const plainly = (action: string) => { const words = action.replace(/[._]/g, " "); return words[0]!.toUpperCase() + words.slice(1); };

/** What a change to a membership said it would do. */
const says = (after: unknown) => (after && typeof after === "object" && "says" in after && typeof after.says === "string" ? after.says : undefined);

/** The record or the release an entry is about. */
function About({ entry: e }: { entry: AuditEntry }) {
  const address = useAddress();
  const { title, kind, reason } = ((e.after ?? e.before ?? {}) as Record<string, string | undefined>);
  if (!title || !/^(content|release|image)$/.test(e.subject_type)) return null;
  const to = e.subject_type === "content" ? address(kind ?? "", e.subject_id) : e.subject_type === "release" ? `/changes/releases/${e.subject_id}` : "/images";
  return <> <Link className="link" to={to}>{title}</Link>{reason && <small>{reason}</small>}</>;
}

/** The audit log in words, one row for each change. `own` leaves out the person when the page is about them. */
export function Entries({ entries, own }: { entries: AuditEntry[]; own?: boolean }) {
  return (
    <table className="log">
      <thead><tr><th scope="col">When</th><th scope="col">What</th><th scope="col">By</th></tr></thead>
      <tbody>
        {entries.map((e) => {
          const actor = e.actor as { name?: string; made_by?: { name?: string } | null };
          const by = `${actor.name ?? "Harbor"}${actor.made_by?.name ? `, a key made by ${actor.made_by.name}` : ""}`;
          const changed = e.action === "person.updated" ? Object.keys((e.after ?? {}) as object) : [];
          return (
            <tr key={e.id}>
              <td><time dateTime={e.occurred_at}>{dayOf(e.occurred_at) === today() ? clock(e.occurred_at) : moment(e.occurred_at)}</time></td>
              <td>
                <Addresses text={own ? { "person.created": "Added", "note.added": "Wrote a note", "person.updated": "Changed" }[e.action] ?? sentence(e, own) : sentence(e)} />
                {!own && e.person_id && <> <Link className="link" to={`/members/${e.person_id}`}><Addresses text={e.person_name ?? "someone"} /></Link></>}
                <About entry={e} />
                {e.subject_type === "import" && <> <Link className="link" to={`/move/${e.subject_id}`}>View</Link></>}
                {[...detail(e), ...moneyDetail(e)].map((d) => <small key={d}><Addresses text={d} /></small>)}
                {says(e.after) && <small><Addresses text={local(says(e.after)!)} /></small>}
                {changed.map((f) => <small key={f}><Addresses text={`${fields[f] ?? f}: ${show(f, (e.before as Record<string, unknown>)?.[f])}, now ${show(f, (e.after as Record<string, unknown>)?.[f])}`} /></small>)}
                <small className="by">By <Addresses text={by} /></small>
              </td>
              <td><Addresses text={by} /></td>
            </tr>
          );
        })}
      </tbody>
    </table>
  );
}

/** All of it, or what is about one person. */
export function Log({ person, signIns = true }: { person?: string; signIns?: boolean }) {
  const q = useInfiniteQuery({
    queryKey: ["audit", person, signIns], placeholderData: keepPreviousData, initialPageParam: undefined as string | undefined,
    queryFn: ({ pageParam }) => ask(api.GET("/v1/audit-log", { params: { query: { person_id: person, after: pageParam, sign_ins: signIns } } })),
    getNextPageParam: (last) => last.next ?? undefined,
  });
  const entries = q.data?.pages.flatMap((p) => p.entries) ?? [];
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data) return <Loading rows={8} />;
  if (!entries.length) return <Empty title={person ? "Nothing has changed since this person was moved in" : "Nothing has happened yet"} />;
  return <><Entries entries={entries} own={Boolean(person)} />{q.hasNextPage && <More busy={q.isFetchingNextPage} load={() => q.fetchNextPage()} />}</>;
}

export function Activity() {
  const [shown, setShown] = useState(false);
  return (
    <Page title="Activity" about="Every change, by people and programs. Nobody can edit it.">
      <div className="search"><Tick label="Show sign ins" checked={shown} onChange={(e) => setShown(e.target.checked)} /></div>
      <Log signIns={shown} />
    </Page>
  );
}
