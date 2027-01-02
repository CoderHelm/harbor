import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Failure, type Schemas } from "../../api";
import { phone } from "../../format";
import { useKept } from "../../kept";
import { Choose, Failed } from "../../ui";
import { call, renew, say } from "./data";
import { Aloud, Back, Drawn, Nothing, Part, Row } from "./parts";

type All = Schemas["MessageChoices"];
type Choice = Schemas["MessageChoice"];
const named = (c: Choice) => `${c.purpose === "news" ? "News" : "Your membership"} by ${c.channel === "sms" ? "text" : "email"}`;
const tongue = (code: string) => { const own = new Intl.DisplayNames([code], { type: "language" }).of(code) ?? code; return own.charAt(0).toLocaleUpperCase(code) + own.slice(1); };

/** What somebody gets from the club, and what of it they want. */
export function Choices() {
  const asked = useQuery({ queryKey: ["my", "choices"], queryFn: () => call<All>("/message-choices") }), all = asked.data, tongues = all && (all.languages.length > 1 || all.language);
  const client = useQueryClient(), keep = (now: All) => { client.setQueryData(["my", "choices"], now); say("Saved."); void renew(client); };
  const speak = useKept((language: string | null, key) => call<All>("/language", { language }, key, "PUT"), keep);
  return (
    <>
      <Back to="/my/messages">Messages</Back>
      <h1 tabIndex={-1}>What we send you</h1>
      <div className="m-children">
        <Part title={tongues ? "Messages" : undefined} asked={asked} rows={3}>{all && <ul>{all.choices.map((c) => <One key={c.channel + c.purpose} choice={c} keep={keep} />)}</ul>}</Part>
        {tongues && (
          <Part title="Language">
            <div className="m-form">
              <Choose label="Language of messages" value={(speak.isPending ? speak.variables : all.language) ?? ""} onChange={(e) => { if (!speak.isPending) speak.mutate(e.target.value || null); }}>
                <option value="">The language of the club</option>
                {[...new Set([...all.languages, ...(all.language ? [all.language] : [])])].map((l) => <option key={l} value={l}>{tongue(l)}</option>)}
              </Choose>
              {speak.error && <Failed error={speak.error} />}
            </div>
            <Nothing>A message that is not written in it comes in the language of the club.</Nothing>
          </Part>
        )}
      </div>
    </>
  );
}

/** One kind of message by one way. What can't be turned on here says what to do for it, and has nothing to press. */
function One({ choice: c, keep }: { choice: Choice; keep: (now: All) => void }) {
  const text = c.channel === "sms", save = useKept((agreed: boolean, key) => call<All>("/message-choices", { channel: c.channel, purpose: c.purpose, agreed }, key, "PUT"), keep);
  const where = c.address && (text ? phone(c.address) : c.address);
  // What needs a phone first leads to where it is written.
  if (text && !c.address && !c.agreed) return <Row title={named(c)} text="Add a phone number first" to="/my/details" />;
  const not = !c.address ? (text ? "We have no phone number for you." : "We have no email for you. Please see the front desk.")
    : c.stopped === "asked" ? "You replied STOP. Reply START to the last text to get texts again."
    : c.stopped ? `Messages to ${where} do not arrive. Please see the front desk.` : undefined;
  const words = not ?? (!c.may_change ? "We always email you about your membership, payments and cancelled classes." : c.said === "club" && !c.agreed ? "You told the club no." : where);
  // What was said yes to can still be taken back while nothing arrives.
  const locked = !c.may_change || (Boolean(not) && !c.agreed);
  const inner = <span><b>{named(c)}</b><Aloud /><small>{words}</small>{Boolean(save.error) && <small className="problem" role="alert">{save.error instanceof Failure ? save.error.message : "Something went wrong. Try again."}</small>}</span>;
  return (
    <li>
      {locked ? <div className="m-person">{inner}</div> : (
        <label className="m-person">{inner}<input type="checkbox" checked={save.isPending ? save.variables : c.agreed} aria-disabled={save.isPending || undefined} onChange={(e) => { if (!save.isPending) save.mutate(e.target.checked); }} /><i className="m-box" aria-hidden="true"><Drawn name="tick" size={16} /></i></label>
      )}
    </li>
  );
}
