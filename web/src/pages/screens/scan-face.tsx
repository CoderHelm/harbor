import { type ReactNode, useLayoutEffect, useRef } from "react";
import { Sign } from "../desk/answer";
import { say, type Screens, welcome } from "./look";
import { type Fetched, Picture } from "./picture";

/** What a scan screen says. */
export type Says = { look: "waiting" | "checking" | "counter" | "again" } | { look: "yes"; name?: string | null; photo?: Fetched; missing?: boolean };

/** The colors a club chose, for the element that fills the screen. */
export const dress = (s: Screens) => `${s.answers} on-${s.background} accent-${s.accent}`;

/** A person behind a desk. */
const AtDesk = () => <svg className="at-counter" viewBox="0 0 56 56" overflow="visible" aria-hidden="true"><circle cx="28" cy="28" r="28" /><path d="M28 11a6 6 0 1 1 0 12a6 6 0 1 1 0-12M17 35c0-13 22-13 22 0zM10 38h36v5h-36z" /></svg>;

const steps = [1, 0.86, 0.74, 0.64, 0.55, 0.47, 0.4, 0.34, 0.29];

/** One sentence in one size. It gets a step smaller until it stands in two lines, and everything around it on the screen. */
function Word({ children, of, long = of.length > 14 }: { children: ReactNode; of: string; long?: boolean }) {
  const its = useRef<HTMLElement>(null);
  useLayoutEffect(() => {
    const e = its.current!, box = e.closest<HTMLElement>(".scan-says")!, words = document.createRange();
    const fit = () => {
      e.classList.remove("cut");
      e.style.width = "";
      const fits = (step: number) => {
        e.style.setProperty("--step", String(step));
        const line = Number.parseFloat(getComputedStyle(e).lineHeight), side = Number.parseFloat(getComputedStyle(box).paddingLeft), room = box.getBoundingClientRect();
        words.selectNodeContents(e);
        const { left, right } = words.getBoundingClientRect();
        return e.offsetHeight < line * 2.5 && left >= room.left + side - 1 && right <= room.right - side + 1 && box.scrollHeight <= box.clientHeight + 1;
      };
      if (!steps.some(fits)) e.classList.add("cut");
      // As wide as its longer line, so that sign and sentence stand in the middle together.
      e.style.width = `${Math.ceil(words.getBoundingClientRect().width) + 1}px`;
    };
    fit();
    const seen = new ResizeObserver(fit);
    seen.observe(box);
    // Letters that arrive late are wider than the ones that stood in for them.
    document.fonts.addEventListener("loadingdone", fit);
    return () => { seen.disconnect(); document.fonts.removeEventListener("loadingdone", fit); };
  }, [of]);
  return <strong ref={its} className={long ? "long" : undefined}>{children}</strong>;
}

export function ScanFace({ says, screens, logo }: { says: Says; screens: Screens; logo?: Fetched }) {
  const { words } = screens;
  if (says.look === "yes") {
    const [before, name, after] = welcome(words, says.name), { photo } = says;
    return (
      <>
        {photo ? <Picture name="scan-photo" of={photo} /> : <Sign of="yes" />}
        <div>
          <Word of={`${before}${name}${after}`} long={(before + after).length > 14}>{before}{name && <b>{name}</b>}{after}</Word>
          {photo && <Sign of="yes" />}
          {says.missing && <p>Please stop by the front desk for a photo</p>}
        </div>
      </>
    );
  }
  if (says.look === "again") return <><Sign of="again" /><Word of={say(words, "scan_again")}>{say(words, "scan_again")}</Word><p>Hold your card or phone up to the scanner again</p></>;
  if (says.look === "counter") return <><AtDesk /><Word long of={say(words, "see_desk")}>{say(words, "see_desk")}</Word>{say(words, "see_desk_more") && <p>{say(words, "see_desk_more")}</p>}</>;
  // While it takes long the word changes, and keeps the place of the one before with everything around it.
  const waiting = <Word long={false} of={say(words, "waiting")}>{say(words, "waiting")}</Word>;
  return <>{logo && <Picture name="scan-logo" of={logo} />}{says.look === "checking" ? <div className="scan-checking">{waiting}<Word of="Checking">Checking</Word></div> : waiting}</>;
}
