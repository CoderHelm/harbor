-- What a club sells, the rules for selling it, and what it says: drafts, approvals, fixed versions, releases and images.

-- A kind of record. Its fields drive the form, the checks, the API and the words in the history.
CREATE TABLE catalog.kind (
  code          text PRIMARY KEY,
  sort          int NOT NULL,
  needs_review  boolean NOT NULL,
  -- everything else about it, as in harbor_core::content::Kind
  definition    jsonb NOT NULL CHECK (jsonb_typeof(definition -> 'fields') = 'array')
);

-- A record, for good. What it says is in its draft and its versions. A plan has the same id in catalog.plan.
CREATE TABLE catalog.item (
  id          uuid PRIMARY KEY,
  kind        text NOT NULL REFERENCES catalog.kind (code),
  created_at  timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX item_kind ON catalog.item (kind, id);

-- Changes that go out together.
CREATE TABLE catalog.release (
  id            uuid PRIMARY KEY,
  name          text NOT NULL CHECK (name <> ''),
  -- the day it is meant to go out. Nothing is the moment it is published
  starts_on     date,
  published_at  timestamptz,
  published_by  jsonb,
  created_by    jsonb NOT NULL,
  version       int NOT NULL DEFAULT 1,
  created_at    timestamptz NOT NULL DEFAULT now(),
  updated_at    timestamptz NOT NULL DEFAULT now(),
  CHECK ((published_at IS NULL) = (published_by IS NULL))
);

-- What somebody is working on. Members see none of it.
CREATE TABLE catalog.draft (
  item_id     uuid PRIMARY KEY REFERENCES catalog.item (id),
  title       text NOT NULL,
  body        jsonb NOT NULL,
  -- publishing it takes the record away
  retires     boolean NOT NULL DEFAULT false,
  -- the number of the version it was begun from
  based_on    int,
  -- the number of the earlier version it brings back, until somebody changes it
  restored_from int,
  -- everyone who changed it. None of them may approve it
  writers     jsonb NOT NULL,
  -- who asked for a review of which version of the draft
  asked       jsonb,
  release_id  uuid REFERENCES catalog.release (id),
  version     int NOT NULL DEFAULT 1,
  created_at  timestamptz NOT NULL DEFAULT now(),
  updated_at  timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX draft_release ON catalog.draft (release_id) WHERE release_id IS NOT NULL;

-- A second person's answer. It holds what they saw, so it can never be used for anything else.
CREATE TABLE catalog.approval (
  id             uuid PRIMARY KEY,
  item_id        uuid NOT NULL REFERENCES catalog.item (id),
  draft_version  int NOT NULL,
  approved       boolean NOT NULL,
  body           jsonb NOT NULL,
  retires        boolean NOT NULL,
  note           text,
  by             jsonb NOT NULL,
  created_at     timestamptz NOT NULL DEFAULT now(),
  CHECK (approved OR note IS NOT NULL)
);
CREATE INDEX approval_item ON catalog.approval (item_id, created_at DESC);

-- What was published. Never edited afterwards.
CREATE TABLE catalog.version (
  id            uuid PRIMARY KEY,
  item_id       uuid NOT NULL REFERENCES catalog.item (id),
  number        int NOT NULL CHECK (number > 0),
  title         text NOT NULL,
  body          jsonb NOT NULL,
  -- the clubs it is for. None is every club
  clubs         uuid[] NOT NULL DEFAULT '{}',
  -- from this version on the record is gone
  retires       boolean NOT NULL DEFAULT false,
  -- the first day it counts, in each club's own time zone. Nothing is since always
  starts_on     date,
  origin        text NOT NULL CHECK (origin IN ('harbor', 'import')),
  restored_from int,
  written_by    jsonb NOT NULL,
  approval_id   uuid REFERENCES catalog.approval (id),
  published_by  jsonb NOT NULL,
  release_id    uuid REFERENCES catalog.release (id),
  published_at  timestamptz NOT NULL DEFAULT now(),
  UNIQUE (item_id, number),
  CHECK (origin = 'import' OR starts_on IS NOT NULL)
);
CREATE INDEX version_in_effect ON catalog.version (item_id, starts_on DESC NULLS LAST, number DESC);
CREATE INDEX version_release ON catalog.version (release_id) WHERE release_id IS NOT NULL;

-- A version that was called off before its day.
CREATE TABLE catalog.called_off (
  version_id  uuid PRIMARY KEY REFERENCES catalog.version (id),
  by          jsonb NOT NULL,
  created_at  timestamptz NOT NULL DEFAULT now()
);

-- Versions whose day has not come yet at a club. A row goes, once, when it does.
CREATE TABLE catalog.due (
  version_id  uuid NOT NULL REFERENCES catalog.version (id),
  club_id     uuid NOT NULL,
  starts_on   date NOT NULL,
  PRIMARY KEY (version_id, club_id)
);
CREATE INDEX due_day ON catalog.due (starts_on);

-- Every version that counts, called off ones left out.
CREATE VIEW catalog.standing_version AS
  SELECT v.*, i.kind FROM catalog.version v JOIN catalog.item i ON i.id = v.item_id
  WHERE NOT EXISTS (SELECT 1 FROM catalog.called_off c WHERE c.version_id = v.id);

-- An image, made into web sizes. The file that was sent is not kept.
CREATE TABLE catalog.image (
  id          uuid PRIMARY KEY,
  name        text NOT NULL,
  alt         text NOT NULL CHECK (alt <> ''),
  state       text NOT NULL CHECK (state IN ('waiting', 'ready')),
  size_bytes  bigint NOT NULL,
  width       int,
  height      int,
  -- the widths it is kept in and what each is: [{"width": 640, "type": "image/jpeg"}]
  sizes       jsonb NOT NULL DEFAULT '[]',
  added_by    jsonb NOT NULL,
  version     int NOT NULL DEFAULT 1,
  created_at  timestamptz NOT NULL DEFAULT now(),
  updated_at  timestamptz NOT NULL DEFAULT now(),
  CHECK (state = 'waiting' OR (width > 0 AND height > 0))
);
CREATE INDEX image_time ON catalog.image (created_at DESC, id DESC);

CREATE TRIGGER version_only_added_to BEFORE UPDATE OR DELETE OR TRUNCATE ON catalog.version
  FOR EACH STATEMENT EXECUTE FUNCTION platform.only_added_to();
CREATE TRIGGER approval_only_added_to BEFORE UPDATE OR DELETE OR TRUNCATE ON catalog.approval
  FOR EACH STATEMENT EXECUTE FUNCTION platform.only_added_to();
CREATE TRIGGER called_off_only_added_to BEFORE UPDATE OR DELETE OR TRUNCATE ON catalog.called_off
  FOR EACH STATEMENT EXECUTE FUNCTION platform.only_added_to();

-- A price, a rule or a legal text goes out only as a second person approved it, to the letter.
CREATE FUNCTION catalog.version_is_approved() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF NEW.origin = 'harbor'
    AND (SELECT k.needs_review FROM catalog.item i JOIN catalog.kind k ON k.code = i.kind WHERE i.id = NEW.item_id)
    AND NOT EXISTS (
      SELECT 1 FROM catalog.approval a
      WHERE a.id = NEW.approval_id AND a.item_id = NEW.item_id AND a.approved AND a.body = NEW.body AND a.retires = NEW.retires
        AND a.by ->> 'kind' = 'staff'
        AND NOT NEW.written_by @> jsonb_build_array(jsonb_build_object('id', a.by -> 'id')))
  THEN
    RAISE EXCEPTION 'version % of % was not approved by a second person', NEW.number, NEW.item_id;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER version_is_approved BEFORE INSERT ON catalog.version
  FOR EACH ROW EXECUTE FUNCTION catalog.version_is_approved();

INSERT INTO catalog.kind (code, sort, needs_review, definition) VALUES
('plan', 10, true, $j${
  "name": "Plan", "plural": "Plans", "section": "sell", "public": true, "sold": true, "title_from": "name", "summary_from": ["billing_cadence", "clubs"],
  "about": "A membership people join and pay for again and again.",
  "fields": [
    { "name": "name", "label": "Name", "type": "text", "required": true, "section": "What members see" },
    { "name": "description", "label": "In one sentence", "type": "long_text", "help": "Shown beside the price.", "section": "What members see" },
    { "name": "image", "label": "Image", "type": "image", "section": "What members see" },
    { "name": "story", "label": "More about it", "type": "rich", "section": "What members see" },
    { "name": "billing_cadence", "label": "Paid", "type": "choice", "required": true, "start": "monthly", "section": "Terms", "options": [
      { "value": "monthly", "label": "Every month" }, { "value": "yearly", "label": "Every year" }, { "value": "once", "label": "Once" }] },
    { "name": "people_covered", "label": "People it covers", "type": "number", "required": true, "min": 1, "max": 50, "start": 1, "unit": "people", "section": "Terms" },
    { "name": "commitment_months", "label": "Shortest stay", "type": "number", "min": 0, "max": 120, "unit": "months", "help": "Leave it empty when people may leave at any time.", "section": "Terms" },
    { "name": "notice_days", "label": "Notice to leave", "type": "number", "min": 0, "max": 365, "unit": "days", "section": "Terms" },
    { "name": "clubs", "label": "Sold at", "type": "clubs", "section": "Where" },
    { "name": "join_online", "label": "People can join on the website", "type": "yes_no", "start": true, "section": "Where" },
    { "name": "staff_note", "label": "Note for staff", "type": "long_text", "private": true, "help": "Members never see this.", "section": "Where" }
  ] }$j$),
('pack', 20, true, $j${
  "name": "Session pack", "plural": "Session packs", "section": "sell", "public": true, "sold": true, "title_from": "name", "summary_from": ["sessions", "good_for_days", "clubs"],
  "about": "A number of visits or lessons paid for ahead.",
  "fields": [
    { "name": "name", "label": "Name", "type": "text", "required": true, "section": "What members see" },
    { "name": "description", "label": "In one sentence", "type": "long_text", "section": "What members see" },
    { "name": "image", "label": "Image", "type": "image", "section": "What members see" },
    { "name": "sessions", "label": "Sessions in it", "type": "number", "required": true, "min": 1, "max": 1000, "unit": "sessions", "section": "Terms" },
    { "name": "services", "label": "Good for", "type": "links", "to": ["service"], "help": "Leave it empty when any service counts.", "section": "Terms" },
    { "name": "good_for_days", "label": "Use them within", "type": "number", "min": 1, "max": 3650, "unit": "days", "help": "Leave it empty when they never run out.", "section": "Terms" },
    { "name": "can_share", "label": "The household can share it", "type": "yes_no", "start": false, "section": "Terms" },
    { "name": "clubs", "label": "Sold at", "type": "clubs", "section": "Where" }
  ] }$j$),
('service', 30, true, $j${
  "name": "Service", "plural": "Services", "section": "sell", "public": true, "sold": true, "title_from": "name", "summary_from": ["minutes", "people", "clubs"],
  "about": "Something people book with somebody or somewhere, such as a lesson or a court.",
  "fields": [
    { "name": "name", "label": "Name", "type": "text", "required": true, "section": "What members see" },
    { "name": "description", "label": "In one sentence", "type": "long_text", "section": "What members see" },
    { "name": "image", "label": "Image", "type": "image", "section": "What members see" },
    { "name": "minutes", "label": "How long it takes", "type": "number", "min": 5, "max": 1440, "unit": "minutes", "section": "Terms" },
    { "name": "people", "label": "People at once", "type": "number", "min": 1, "max": 500, "start": 1, "unit": "people", "section": "Terms" },
    { "name": "clubs", "label": "Offered at", "type": "clubs", "section": "Where" }
  ] }$j$),
('fee', 40, true, $j${
  "name": "Fee", "plural": "Fees", "section": "sell", "public": true, "sold": true, "title_from": "name", "summary_from": ["charged", "clubs"],
  "about": "A charge that comes with something else, such as joining or missing a class.",
  "fields": [
    { "name": "name", "label": "Name", "type": "text", "required": true },
    { "name": "description", "label": "What it is for", "type": "long_text" },
    { "name": "charged", "label": "Charged", "type": "choice", "required": true, "options": [
      { "value": "joining", "label": "On joining" }, { "value": "guest", "label": "For a guest" }, { "value": "late_cancel", "label": "For a late cancellation" }, { "value": "no_show", "label": "For not turning up" },
      { "value": "freeze", "label": "While frozen" }, { "value": "leaving", "label": "On leaving early" }, { "value": "card", "label": "For a new card" }, { "value": "by_hand", "label": "When staff add it" }] },
    { "name": "clubs", "label": "Charged at", "type": "clubs" }
  ] }$j$),
('retail', 50, true, $j${
  "name": "Shop item", "plural": "Shop items", "section": "sell", "public": true, "sold": true, "title_from": "name", "summary_from": ["code", "clubs"],
  "about": "Something handed over at the desk.",
  "fields": [
    { "name": "name", "label": "Name", "type": "text", "required": true },
    { "name": "description", "label": "In one sentence", "type": "long_text" },
    { "name": "image", "label": "Image", "type": "image" },
    { "name": "code", "label": "Bar code", "type": "text", "private": true },
    { "name": "stock_kept", "label": "Count how many are left", "type": "yes_no", "start": true, "private": true },
    { "name": "clubs", "label": "Sold at", "type": "clubs" }
  ] }$j$),
('price', 60, true, $j${
  "name": "Price", "plural": "Prices", "section": "sell", "public": false, "sold": false, "title_from": "product", "summary_from": ["amount", "clubs"],
  "about": "What something costs, at which clubs and for how long.",
  "fields": [
    { "name": "product", "label": "What it is the price of", "type": "link", "required": true, "to": ["plan", "pack", "service", "fee", "retail"] },
    { "name": "amount", "label": "Price", "type": "money", "required": true },
    { "name": "clubs", "label": "At", "type": "clubs", "help": "Clubs with another currency need a price of their own." },
    { "name": "starts_on", "label": "First day", "type": "date", "section": "Only for a while", "help": "Leave both empty for the standing price. A price with dates goes before the standing one." },
    { "name": "ends_on", "label": "Last day", "type": "date", "section": "Only for a while" }
  ] }$j$),
('offer', 70, true, $j${
  "name": "Price rule or offer", "plural": "Price rules and offers", "section": "sell", "public": false, "sold": false, "title_from": "name", "summary_from": ["change", "percent", "amount", "clubs"],
  "about": "Who pays something other than the price, and why.",
  "fields": [
    { "name": "name", "label": "Name", "type": "text", "required": true, "help": "Members see this on their bill." },
    { "name": "change", "label": "They get", "type": "choice", "required": true, "start": "percent", "section": "What changes", "options": [
      { "value": "percent", "label": "A percentage off" }, { "value": "amount", "label": "An amount off" }, { "value": "set", "label": "A price of their own" }] },
    { "name": "percent", "label": "Percentage off", "type": "percent", "required": true, "min": 1, "show_when": { "field": "change", "is": ["percent"] }, "section": "What changes" },
    { "name": "amount", "label": "Amount", "type": "money", "required": true, "show_when": { "field": "change", "is": ["amount", "set"] }, "section": "What changes" },
    { "name": "first_months", "label": "For the first", "type": "number", "min": 1, "max": 60, "unit": "months", "help": "Leave it empty when it stays for good.", "section": "What changes" },
    { "name": "combines", "label": "Can be used together with others", "type": "yes_no", "start": false, "section": "What changes" },
    { "name": "products", "label": "On", "type": "links", "to": ["plan", "pack", "service", "fee", "retail"], "help": "Leave it empty for everything you sell.", "section": "What it is on" },
    { "name": "clubs", "label": "At", "type": "clubs", "section": "What it is on" },
    { "name": "min_age", "label": "Youngest", "type": "number", "min": 0, "max": 120, "unit": "years", "section": "Who gets it" },
    { "name": "max_age", "label": "Oldest", "type": "number", "min": 0, "max": 120, "unit": "years", "section": "Who gets it" },
    { "name": "household_min", "label": "People in the household, at least", "type": "number", "min": 2, "max": 30, "unit": "people", "section": "Who gets it" },
    { "name": "company", "label": "Works for", "type": "text", "help": "The company's name as staff write it.", "section": "Who gets it" },
    { "name": "member_months_min", "label": "Member for at least", "type": "number", "min": 0, "max": 1200, "unit": "months", "section": "Who gets it" },
    { "name": "member_months_max", "label": "Member for at most", "type": "number", "min": 0, "max": 1200, "unit": "months", "help": "Use 0 for people who are joining.", "section": "Who gets it" },
    { "name": "code", "label": "Code to ask for", "type": "text", "help": "Leave it empty when nobody has to ask.", "section": "Who gets it" },
    { "name": "starts_on", "label": "First day", "type": "date", "section": "Only for a while" },
    { "name": "ends_on", "label": "Last day", "type": "date", "section": "Only for a while" }
  ] }$j$),
('entitlement', 80, true, $j${
  "name": "What it lets you do", "plural": "What a purchase allows", "section": "sell", "public": true, "sold": false, "title_from": "name", "summary_from": ["products", "times", "per"],
  "about": "Where a plan or a pack lets people in, and what they may book.",
  "fields": [
    { "name": "name", "label": "In a few words", "type": "text", "required": true, "help": "Such as Pool and gym, any time." },
    { "name": "products", "label": "Comes with", "type": "links", "to": ["plan", "pack"], "required": true },
    { "name": "allows", "label": "They may", "type": "choice", "required": true, "start": "enter", "options": [{ "value": "enter", "label": "Come in" }, { "value": "book", "label": "Book" }] },
    { "name": "services", "label": "Which services", "type": "links", "to": ["service"], "show_when": { "field": "allows", "is": ["book"] }, "help": "Leave it empty for all of them." },
    { "name": "areas", "label": "Which areas", "type": "words", "help": "Such as Pool or Courts. Leave it empty for the whole club." },
    { "name": "times", "label": "How many times", "type": "number", "min": 1, "max": 1000, "unit": "times", "help": "Leave it empty for no limit.", "section": "How often" },
    { "name": "per", "label": "Every", "type": "choice", "start": "month", "section": "How often", "options": [
      { "value": "day", "label": "Day" }, { "value": "week", "label": "Week" }, { "value": "month", "label": "Month" }, { "value": "year", "label": "Year" }, { "value": "purchase", "label": "Purchase" }] },
    { "name": "from_time", "label": "From", "type": "time", "section": "When", "help": "Leave both empty for all day." },
    { "name": "to_time", "label": "To", "type": "time", "section": "When" },
    { "name": "days", "label": "Days", "type": "choices", "section": "When", "options": [
      { "value": "mon", "label": "Monday" }, { "value": "tue", "label": "Tuesday" }, { "value": "wed", "label": "Wednesday" }, { "value": "thu", "label": "Thursday" }, { "value": "fri", "label": "Friday" }, { "value": "sat", "label": "Saturday" }, { "value": "sun", "label": "Sunday" }] },
    { "name": "clubs", "label": "Works at", "type": "clubs", "section": "Where" },
    { "name": "home_only", "label": "Only at the club they joined", "type": "yes_no", "start": false, "section": "Where" }
  ] }$j$),
('freeze_policy', 110, true, $j${
  "name": "Freeze rule", "plural": "Freezes", "section": "rules", "public": true, "sold": false, "title_from": "name", "summary_from": ["max_days", "times_a_year", "clubs"],
  "about": "How long and how often a membership can be paused.",
  "fields": [
    { "name": "name", "label": "Name", "type": "text", "required": true },
    { "name": "products", "label": "For", "type": "links", "to": ["plan"], "help": "Leave it empty for every plan. A rule for one plan goes before one for all." },
    { "name": "clubs", "label": "At", "type": "clubs" },
    { "name": "min_days", "label": "Shortest freeze", "type": "number", "min": 1, "max": 365, "unit": "days", "section": "How long" },
    { "name": "max_days", "label": "Longest freeze", "type": "number", "required": true, "min": 1, "max": 730, "unit": "days", "section": "How long" },
    { "name": "times_a_year", "label": "Times a year", "type": "number", "min": 1, "max": 12, "unit": "times", "section": "How long" },
    { "name": "notice_days", "label": "Asked for ahead", "type": "number", "min": 0, "max": 90, "unit": "days", "section": "How long" },
    { "name": "monthly_fee", "label": "Cost for each month", "type": "money", "section": "What it costs" },
    { "name": "extends_commitment", "label": "The shortest stay gets longer by the same time", "type": "yes_no", "start": true, "section": "What it costs" }
  ] }$j$),
('cancel_policy', 120, true, $j${
  "name": "Cancellation rule", "plural": "Cancellations", "section": "rules", "public": true, "sold": false, "title_from": "name", "summary_from": ["notice_days", "commitment_months", "clubs"],
  "about": "What it takes to leave, and when it counts.",
  "fields": [
    { "name": "name", "label": "Name", "type": "text", "required": true },
    { "name": "products", "label": "For", "type": "links", "to": ["plan"], "help": "Leave it empty for every plan. A rule for one plan goes before one for all." },
    { "name": "clubs", "label": "At", "type": "clubs" },
    { "name": "notice_days", "label": "Notice", "type": "number", "required": true, "min": 0, "max": 365, "unit": "days", "section": "Leaving" },
    { "name": "commitment_months", "label": "Shortest stay", "type": "number", "min": 0, "max": 120, "unit": "months", "section": "Leaving" },
    { "name": "ends", "label": "The last day is", "type": "choice", "required": true, "start": "paid_period", "section": "Leaving", "options": [
      { "value": "notice", "label": "The day the notice is over" }, { "value": "paid_period", "label": "The end of the time already paid for" }] },
    { "name": "early_fee", "label": "Cost of leaving before the shortest stay is over", "type": "money", "section": "Leaving" },
    { "name": "cooling_days", "label": "Full refund within", "type": "number", "min": 0, "max": 90, "unit": "days", "section": "Leaving" },
    { "name": "online", "label": "Members can do it themselves online", "type": "yes_no", "start": true, "section": "Leaving" }
  ] }$j$),
('debt_policy', 130, true, $j${
  "name": "Unpaid balance rule", "plural": "Unpaid balances", "section": "rules", "public": false, "sold": false, "title_from": "name", "summary_from": ["clubs"],
  "about": "What happens, day by day, when a payment does not come in.",
  "fields": [
    { "name": "name", "label": "Name", "type": "text", "required": true },
    { "name": "products", "label": "For", "type": "links", "to": ["plan"], "help": "Leave it empty for every plan." },
    { "name": "clubs", "label": "At", "type": "clubs" },
    { "name": "smallest", "label": "Leave balances alone below", "type": "money" },
    { "name": "steps", "label": "Steps", "type": "lines", "required": true, "fields": [
      { "name": "after_days", "label": "Day", "type": "number", "required": true, "min": 0, "max": 365 },
      { "name": "action", "label": "What happens", "type": "choice", "required": true, "options": [
        { "value": "retry", "label": "Try the payment again" }, { "value": "message", "label": "Send a message" }, { "value": "call", "label": "Ask staff to call" }, { "value": "stop_booking", "label": "Stop new bookings" }, { "value": "stop_entry", "label": "Stop entry" }, { "value": "end", "label": "End the membership" }] },
      { "name": "message", "label": "Which message", "type": "link", "to": ["message"], "show_when": { "field": "action", "is": ["message"] } }] }
  ] }$j$),
('booking_policy', 140, true, $j${
  "name": "Booking rule", "plural": "Bookings", "section": "rules", "public": true, "sold": false, "title_from": "name", "summary_from": ["opens_days", "cancel_hours", "clubs"],
  "about": "When booking opens, how late people can cancel, and what it costs if they do not.",
  "fields": [
    { "name": "name", "label": "Name", "type": "text", "required": true },
    { "name": "products", "label": "For", "type": "links", "to": ["service", "plan"], "help": "Leave it empty for everything that is booked." },
    { "name": "clubs", "label": "At", "type": "clubs" },
    { "name": "opens_days", "label": "Booking opens", "type": "number", "required": true, "min": 0, "max": 365, "unit": "days", "help": "Days before the start.", "section": "Booking" },
    { "name": "opens_at", "label": "At this time of day", "type": "time", "section": "Booking" },
    { "name": "closes_minutes", "label": "Booking closes", "type": "number", "min": 0, "max": 10080, "unit": "minutes", "help": "Minutes before the start.", "section": "Booking" },
    { "name": "most_open", "label": "Most bookings at a time", "type": "number", "min": 1, "max": 500, "unit": "bookings", "section": "Booking" },
    { "name": "cancel_hours", "label": "Cancel for free until", "type": "number", "required": true, "min": 0, "max": 336, "unit": "hours", "help": "Hours before the start.", "section": "Cancelling" },
    { "name": "penalties", "label": "After that", "type": "lines", "section": "Cancelling", "fields": [
      { "name": "when", "label": "When", "type": "choice", "required": true, "options": [{ "value": "late_cancel", "label": "Cancelled late" }, { "value": "no_show", "label": "Did not turn up" }] },
      { "name": "from_time", "label": "From time", "type": "number", "min": 1, "max": 100, "help": "1 is the first time it happens in a month." },
      { "name": "what", "label": "What happens", "type": "choice", "required": true, "options": [{ "value": "nothing", "label": "A reminder" }, { "value": "lose_session", "label": "The session is used" }, { "value": "fee", "label": "They pay" }, { "value": "pause", "label": "No booking for a while" }] },
      { "name": "fee", "label": "Amount", "type": "money", "required": true, "show_when": { "field": "what", "is": ["fee"] } },
      { "name": "pause_days", "label": "Pause", "type": "number", "required": true, "min": 1, "max": 90, "unit": "days", "show_when": { "field": "what", "is": ["pause"] } }] },
    { "name": "waitlist", "label": "People can wait for a place", "type": "yes_no", "start": true, "section": "Cancelling" }
  ] }$j$),
('account_map', 150, true, $j${
  "name": "Account", "plural": "Accounting", "section": "rules", "public": false, "sold": false, "title_from": "name", "summary_from": ["account", "tax", "clubs"],
  "about": "Which revenue account and tax category a sale belongs to.",
  "fields": [
    { "name": "name", "label": "Name", "type": "text", "required": true, "help": "Such as Membership income." },
    { "name": "account", "label": "Revenue account", "type": "text", "required": true, "help": "The number or name your accountant uses." },
    { "name": "tax", "label": "Tax category", "type": "text", "required": true, "help": "Such as Standard or Exempt." },
    { "name": "kinds", "label": "For all", "type": "choices", "section": "What it is for", "options": [
      { "value": "plan", "label": "Plans" }, { "value": "pack", "label": "Session packs" }, { "value": "service", "label": "Services" }, { "value": "fee", "label": "Fees" }, { "value": "retail", "label": "Shop items" }] },
    { "name": "products", "label": "Or only for", "type": "links", "to": ["plan", "pack", "service", "fee", "retail"], "help": "One that names a product goes before one for all of them.", "section": "What it is for" },
    { "name": "clubs", "label": "At", "type": "clubs", "section": "What it is for" }
  ] }$j$),
('document', 210, true, $j${
  "name": "Document", "plural": "Documents", "section": "paperwork", "public": false, "sold": false, "title_from": "name", "summary_from": ["use", "clubs"],
  "about": "A contract, a waiver or a policy people read and sign.",
  "fields": [
    { "name": "name", "label": "Name", "type": "text", "required": true },
    { "name": "use", "label": "It is a", "type": "choice", "required": true, "options": [{ "value": "contract", "label": "Contract" }, { "value": "waiver", "label": "Waiver" }, { "value": "policy", "label": "Policy" }, { "value": "consent", "label": "Consent" }] },
    { "name": "clubs", "label": "For", "type": "clubs" },
    { "name": "body", "label": "Text", "type": "rich", "required": true, "fill": [
      { "value": "member_name", "label": "Member's name" }, { "value": "birth_date", "label": "Birth date" }, { "value": "signer_name", "label": "Who signs" }, { "value": "club_name", "label": "Club" }, { "value": "plan_name", "label": "Plan" }, { "value": "price", "label": "Price" }, { "value": "today", "label": "Today's date" }] }
  ] }$j$),
('form', 220, false, $j${
  "name": "Form", "plural": "Forms", "section": "paperwork", "public": true, "sold": false, "title_from": "name", "summary_from": ["clubs"],
  "about": "Questions people answer, such as about their health or an emergency contact.",
  "fields": [
    { "name": "name", "label": "Name", "type": "text", "required": true },
    { "name": "intro", "label": "Why you ask", "type": "long_text" },
    { "name": "questions", "label": "Questions", "type": "lines", "required": true, "fields": [
      { "name": "question", "label": "Question", "type": "text", "required": true },
      { "name": "answer", "label": "Answer", "type": "choice", "required": true, "options": [{ "value": "short", "label": "A few words" }, { "value": "long", "label": "A paragraph" }, { "value": "yes_no", "label": "Yes or no" }, { "value": "one_of", "label": "One of these" }, { "value": "date", "label": "A date" }] },
      { "name": "choices", "label": "Choices", "type": "words", "required": true, "show_when": { "field": "answer", "is": ["one_of"] } },
      { "name": "must", "label": "Needed", "type": "yes_no" }] },
    { "name": "clubs", "label": "For", "type": "clubs" }
  ] }$j$),
('requirement', 230, true, $j${
  "name": "Signature rule", "plural": "Who signs what", "section": "paperwork", "public": true, "sold": false, "title_from": "document", "summary_from": ["signer", "before", "renew_months"],
  "about": "Which paperwork a plan or an activity needs, who signs it and how often.",
  "fields": [
    { "name": "document", "label": "Document or form", "type": "link", "to": ["document", "form"], "required": true },
    { "name": "products", "label": "Needed for", "type": "links", "to": ["plan", "pack", "service"], "help": "Leave it empty when everyone needs it." },
    { "name": "clubs", "label": "At", "type": "clubs" },
    { "name": "signer", "label": "Who signs", "type": "choice", "required": true, "start": "member", "options": [{ "value": "member", "label": "Each person, or a guardian for a child" }, { "value": "payer", "label": "Whoever pays" }, { "value": "guardian", "label": "Only the guardians of children" }] },
    { "name": "before", "label": "Before", "type": "choice", "required": true, "start": "joining", "options": [{ "value": "joining", "label": "Joining" }, { "value": "booking", "label": "The first booking" }, { "value": "entry", "label": "The first visit" }] },
    { "name": "renew_months", "label": "Sign again every", "type": "number", "min": 1, "max": 120, "unit": "months", "help": "Leave it empty when once is enough." }
  ] }$j$),
('message', 240, false, $j${
  "name": "Message", "plural": "Messages", "section": "paperwork", "public": false, "sold": false, "title_from": "name", "summary_from": ["when", "by", "clubs"],
  "about": "What is sent, and what sets it off.",
  "fields": [
    { "name": "name", "label": "Name", "type": "text", "required": true },
    { "name": "when", "label": "Sent when", "type": "choice", "required": true, "options": [
      { "value": "joined", "label": "Somebody joins" }, { "value": "payment_failed", "label": "A payment fails" }, { "value": "payment_taken", "label": "A payment is taken" }, { "value": "freeze_started", "label": "A freeze starts" }, { "value": "freeze_ending", "label": "A freeze is about to end" },
      { "value": "membership_ending", "label": "A membership is about to end" }, { "value": "booking_made", "label": "A booking is made" }, { "value": "booking_cancelled", "label": "A booking is cancelled" }, { "value": "place_free", "label": "A place comes free" }, { "value": "document_due", "label": "A document has to be signed" }, { "value": "birthday", "label": "It is their birthday" }] },
    { "name": "days", "label": "Days before or after", "type": "number", "min": 0, "max": 365, "unit": "days" },
    { "name": "by", "label": "Sent by", "type": "choices", "required": true, "start": ["email"], "options": [{ "value": "email", "label": "Email" }, { "value": "text", "label": "Text message" }] },
    { "name": "marketing", "label": "Only to people who said yes to news", "type": "yes_no", "start": false },
    { "name": "subject", "label": "Subject", "type": "text", "required": true, "section": "What it says", "fill": [{ "value": "first_name", "label": "First name" }, { "value": "club_name", "label": "Club" }, { "value": "plan_name", "label": "Plan" }] },
    { "name": "body", "label": "Text", "type": "rich", "required": true, "section": "What it says", "fill": [{ "value": "first_name", "label": "First name" }, { "value": "club_name", "label": "Club" }, { "value": "plan_name", "label": "Plan" }, { "value": "amount", "label": "Amount" }, { "value": "date", "label": "Date" }] },
    { "name": "clubs", "label": "For", "type": "clubs" }
  ] }$j$),
('club_details', 340, false, $j${
  "name": "Club details", "plural": "Clubs and hours", "section": "say", "public": true, "sold": false, "title_from": "name", "summary_from": ["phone"],
  "about": "Where a club is, when it is open and how to reach it.",
  "fields": [
    { "name": "name", "label": "Name on the website", "type": "text", "required": true, "section": "The club" },
    { "name": "clubs", "label": "Club", "type": "clubs", "required": true, "section": "The club" },
    { "name": "image", "label": "Image", "type": "image", "section": "The club" },
    { "name": "about", "label": "About the club", "type": "rich", "section": "The club" },
    { "name": "address", "label": "Address", "type": "long_text", "section": "How to reach it" },
    { "name": "phone", "label": "Phone", "type": "text", "section": "How to reach it" },
    { "name": "email", "label": "Email", "type": "text", "section": "How to reach it" },
    { "name": "hours", "label": "Opening hours", "type": "lines", "section": "Hours", "fields": [
      { "name": "days", "label": "Days", "type": "choices", "required": true, "options": [
        { "value": "mon", "label": "Monday" }, { "value": "tue", "label": "Tuesday" }, { "value": "wed", "label": "Wednesday" }, { "value": "thu", "label": "Thursday" }, { "value": "fri", "label": "Friday" }, { "value": "sat", "label": "Saturday" }, { "value": "sun", "label": "Sunday" }] },
      { "name": "opens", "label": "Opens", "type": "time", "required": true }, { "name": "closes", "label": "Closes", "type": "time", "required": true }, { "name": "area", "label": "Only", "type": "text", "help": "Such as Pool. Leave it empty for the whole club." }] },
    { "name": "other_days", "label": "Days that differ", "type": "lines", "section": "Hours", "fields": [
      { "name": "on", "label": "Day", "type": "date", "required": true }, { "name": "closed", "label": "Closed", "type": "yes_no" }, { "name": "opens", "label": "Opens", "type": "time" }, { "name": "closes", "label": "Closes", "type": "time" }, { "name": "why", "label": "Why", "type": "text" }] }
  ] }$j$),
('page', 320, false, $j${
  "name": "Page", "plural": "Pages", "section": "say", "public": true, "sold": false, "title_from": "title", "summary_from": ["path", "clubs"],
  "about": "A page of your website or app.",
  "fields": [
    { "name": "title", "label": "Title", "type": "text", "required": true },
    { "name": "summary", "label": "In one sentence", "type": "long_text", "help": "Shown in search results and links." },
    { "name": "image", "label": "Image at the top", "type": "image" },
    { "name": "body", "label": "Page", "type": "rich", "required": true },
    { "name": "path", "label": "Web address", "type": "slug", "required": true, "section": "Where", "help": "The part after your website's name, such as swim-school." },
    { "name": "clubs", "label": "For", "type": "clubs", "section": "Where" }
  ] }$j$),
('news', 330, false, $j${
  "name": "News", "plural": "News", "section": "say", "public": true, "sold": false, "title_from": "title", "summary_from": ["clubs", "ends_on"],
  "about": "Something members should hear about now.",
  "fields": [
    { "name": "title", "label": "Title", "type": "text", "required": true },
    { "name": "summary", "label": "In one sentence", "type": "long_text", "required": true },
    { "name": "image", "label": "Image", "type": "image" },
    { "name": "body", "label": "The whole story", "type": "rich" },
    { "name": "clubs", "label": "For", "type": "clubs", "section": "Where and how long" },
    { "name": "pinned", "label": "Keep it at the top", "type": "yes_no", "start": false, "section": "Where and how long" },
    { "name": "ends_on", "label": "Last day to show it", "type": "date", "section": "Where and how long" }
  ] }$j$);

-- Memberships, imports and exports go on using catalog.plan. It is a copy of the version of the plan in effect.
ALTER TABLE catalog.plan ADD COLUMN content_version_id uuid REFERENCES catalog.version (id);

-- Terms written straight into catalog.plan, as an import does, become a version. Terms that
-- came from a version already name a new one and are left alone.
CREATE FUNCTION catalog.plan_becomes_a_version() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
  terms jsonb := jsonb_strip_nulls(jsonb_build_object('name', nullif(btrim(NEW.name), ''), 'description', nullif(btrim(NEW.description), ''), 'billing_cadence', NEW.billing_cadence,
    'commitment_months', NEW.commitment_months, 'notice_days', NEW.notice_days, 'people_covered', NEW.people_covered));
  today date := coalesce((SELECT min((now() AT TIME ZONE time_zone)::date) FROM platform.club), current_date);
  last catalog.version;
  writers jsonb := '[{"kind": "import", "name": "Import"}]';
BEGIN
  IF TG_OP = 'INSERT' THEN
    -- An upsert comes by here first. The row that is there already is seen to by its update.
    IF NEW.content_version_id IS NOT NULL OR EXISTS (SELECT 1 FROM catalog.plan WHERE id = NEW.id) THEN
      RETURN NEW;
    END IF;
  ELSIF NEW.content_version_id IS DISTINCT FROM OLD.content_version_id THEN
    RETURN NEW;
  END IF;
  INSERT INTO catalog.item (id, kind) VALUES (NEW.id, 'plan') ON CONFLICT (id) DO NOTHING;
  PERFORM 1 FROM catalog.item WHERE id = NEW.id FOR UPDATE;
  SELECT v.* INTO last FROM catalog.version v
    WHERE v.item_id = NEW.id AND (v.starts_on IS NULL OR v.starts_on <= today) AND NOT EXISTS (SELECT 1 FROM catalog.called_off c WHERE c.version_id = v.id)
    ORDER BY v.starts_on DESC NULLS LAST, v.number DESC LIMIT 1;
  IF last.id IS NULL OR last.retires OR terms <> jsonb_strip_nulls(jsonb_build_object('name', last.body -> 'name', 'description', last.body -> 'description', 'billing_cadence', last.body -> 'billing_cadence',
    'commitment_months', last.body -> 'commitment_months', 'notice_days', last.body -> 'notice_days', 'people_covered', last.body -> 'people_covered')) THEN
    INSERT INTO catalog.version (id, item_id, number, title, body, clubs, starts_on, origin, written_by, published_by)
    VALUES (gen_random_uuid(), NEW.id, coalesce((SELECT max(number) FROM catalog.version WHERE item_id = NEW.id), 0) + 1, NEW.name,
      (coalesce(last.body, '{"join_online": true}') - ARRAY['name', 'description', 'billing_cadence', 'commitment_months', 'notice_days', 'people_covered']) || terms,
      coalesce(last.clubs, '{}'), CASE WHEN last.id IS NOT NULL THEN today END, 'import', writers, writers -> 0)
    RETURNING * INTO last;
  END IF;
  NEW.content_version_id := last.id;
  RETURN NEW;
END $$;
CREATE TRIGGER plan_becomes_a_version BEFORE INSERT OR UPDATE ON catalog.plan
  FOR EACH ROW EXECUTE FUNCTION catalog.plan_becomes_a_version();

-- The clubs where a plan lets people in beside the one they joined at, from the records of what a purchase
-- allows that count today. No clubs is every club.
CREATE TABLE catalog.plan_reach (
  plan_id  uuid NOT NULL REFERENCES catalog.plan (id),
  clubs    uuid[] NOT NULL
);
CREATE INDEX plan_reach_plan ON catalog.plan_reach (plan_id);

CREATE FUNCTION catalog.note_plan_reach() RETURNS void LANGUAGE sql AS $$
  DELETE FROM catalog.plan_reach;
  INSERT INTO catalog.plan_reach (plan_id, clubs)
    SELECT p.id, v.clubs FROM (
      SELECT DISTINCT ON (item_id) * FROM catalog.standing_version
      WHERE kind = 'entitlement' AND (starts_on IS NULL OR starts_on <= (SELECT max((now() AT TIME ZONE time_zone)::date) FROM platform.club))
      ORDER BY item_id, starts_on DESC NULLS LAST, number DESC
    ) v CROSS JOIN jsonb_array_elements_text(v.body -> 'products') product JOIN catalog.plan p ON p.id = product::uuid
    WHERE NOT v.retires AND coalesce(v.body -> 'home_only', 'false') <> 'true';
$$;

-- Whether a person has anything to do with these clubs, now also where their membership lets them in.
-- One that has ended opens no other club.
CREATE OR REPLACE FUNCTION people.at_clubs(who uuid, clubs uuid[]) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT clubs IS NULL
    OR EXISTS (SELECT 1 FROM people.person WHERE id = who AND home_club_id = ANY(clubs))
    OR EXISTS (SELECT 1 FROM billing.account WHERE person_id = who AND club_id = ANY(clubs))
    OR EXISTS (SELECT 1 FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id
         WHERE mp.person_id = who AND (m.club_id = ANY(clubs)
           OR (m.state <> 'ended' AND (mp.ends_on IS NULL OR mp.ends_on >= (SELECT min((now() AT TIME ZONE c.time_zone)::date) FROM platform.club c)) AND EXISTS (SELECT 1 FROM catalog.plan_reach r WHERE r.plan_id = m.plan_id AND (r.clubs = '{}' OR r.clubs && at_clubs.clubs)))))
$$;

-- Every plan that is here already.
UPDATE catalog.plan SET name = name;
ALTER TABLE catalog.plan ADD FOREIGN KEY (id) REFERENCES catalog.item (id);
