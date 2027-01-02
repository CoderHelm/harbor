const nouns: Record<string, string> = {
  session: "a class", pattern: "a weekly class", season: "a season", program: "a program", team: "a team", game: "a game", activity: "an activity", activity_group: "an activity group",
  space: "a room", booking_rule: "a booking rule", qualification: "a qualification", level: "a level", instructor: "a coach's details", hold: "a closure",
};
const verbs: Record<string, string> = { added: "added", created: "added", changed: "changed", updated: "changed", removed: "removed", cancelled: "cancelled", ended: "ended" };

/** An entry of the activity list about the schedule, in words. A person's name follows when the entry is about one. */
export function scheduleWords(action: string, after: Record<string, unknown>, before: Record<string, unknown>, person: boolean): string | null {
  const name = after.name ?? after.title ?? before.name ?? before.title;
  const it = name ? String(name) : null;
  const to = (words: string) => (person ? `${words} for` : words);
  switch (action) {
    case "booking.made": return to(`booked ${it ?? "a class"}`);
    case "booking.promoted": return to(`gave a place in ${it ?? "a class"} from the waitlist`);
    case "booking.cancelled": return to(`cancelled ${it ?? "a booking"}`);
    case "booking.attended": return to(`checked in ${it ?? "a class"}`);
    case "booking.missed": return to(`noted a no show in ${it ?? "a class"}`);
    case "booking.fee_billed": return to("billed a booking fee");
    case "booking.fee_waived": return to("let a booking fee go");
    case "booking.attendance_undone": return to(`took back the check in to ${it ?? "a class"}`);
    case "enrolment.made": return to(after.state === "waiting" ? `added to the waitlist of ${it}` : `enrolled in ${it}`);
    case "enrolment.offered": return person ? `kept a free place in ${it} for` : `kept a free place in ${it}`;
    case "enrolment.went_on": return person ? `gave on the place in ${it} that was kept for` : `gave on a kept place in ${it}`;
    case "enrolment.cancelled": return to(`ended the enrollment in ${it}`);
    case "place.sold": return to(after.how === "billed" ? `billed a place in ${it}` : after.how === "free" ? `gave a free place in ${it}` : `gave a place in ${it} that is paid outside Harbor`);
    case "program.price_set": return `changed the price of ${it}`;
    case "level.passed": return to(`recorded ${it} as passed`);
    case "team.invited": return to(`sent an invitation to ${it}`);
    case "team.playing": return to(`added a player to ${it}`);
    case "team.declined": return to(`turned down the invitation to ${it}`);
    case "team.left": return to(`took a player off ${it}`);
    case "team.added": return person ? `added the team ${it} with` : `added the team ${it}`;
    case "rental.asked": return to(`asked to rent ${after.space ?? "a room"}`);
    case "rental.answered": return to("answered a request to rent a room");
    case "schedule.published": return "published the schedule";
    case "cover.asked": return `asked for cover for ${it}`;
    case "cover.given": return `gave ${it} to ${after.instructor}`;
    case "cover.settled": return `settled ${after.count === 1 ? "a class" : `${after.count} classes`} without a coach`;
    case "cover.taken": return `found cover for ${it}`;
    case "cover.withdrawn": return `took back the request for cover for ${it}`;
    case "season.rolled": return `copied ${after.from} to ${it}`;
    case "program.part_added": return `added ${after.part} to ${it}`;
    case "game.scored": return `recorded ${it} as ${after.home} to ${after.away}`;
  }
  const [what = "", done = ""] = action.split(".");
  if (what === "instructor" && !verbs[done]) return "changed a coach's details";
  const noun = nouns[what];
  const verb = verbs[done];
  return noun && verb ? `${verb} ${it ?? noun}` : null;
}

/** What staff wrote with it: why somebody was let in, and how a place is paid outside Harbor. */
export function scheduleNote(action: string, after: Record<string, unknown>): string | undefined {
  if (action === "enrolment.made" && after.reason) return `Let in: ${after.reason}`;
  return action === "place.sold" && after.paid_how ? `How it is paid: ${after.paid_how}` : undefined;
}
