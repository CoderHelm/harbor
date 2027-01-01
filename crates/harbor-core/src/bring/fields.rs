//! Everything a column in somebody else's file can be, and the words it usually goes by.

use serde::{Deserialize, Serialize};

/// What the rows of a table are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Subject {
    People,
    Memberships,
    Plans,
    Clubs,
    Companies,
    Payers,
    Balances,
    Notes,
    PaymentMethods,
    Payments,
    Invoices,
    PriceChanges,
    Freezes,
    Ignore,
}

pub struct SubjectSpec {
    pub subject: Subject,
    pub label: &'static str,
    pub about: &'static str,
    /// Words in a file's name that point here.
    pub words: &'static [&'static str],
}

pub const SUBJECTS: &[SubjectSpec] = &[
    SubjectSpec {
        subject: Subject::People,
        label: "People",
        about: "One row for each person. Their membership can be on the same row.",
        words: &[
            "people",
            "person",
            "persons",
            "member",
            "members",
            "customer",
            "customers",
            "client",
            "clients",
            "contact",
            "contacts",
            "guest",
            "guests",
            "roster",
            "participant",
            "participants",
            "student",
            "students",
        ],
    },
    SubjectSpec {
        subject: Subject::Memberships,
        label: "Memberships",
        about: "One row for each membership, pointing at a person.",
        words: &["membership", "memberships", "agreement", "agreements", "subscription", "subscriptions", "contract", "contracts", "pass", "passes"],
    },
    SubjectSpec {
        subject: Subject::Plans,
        label: "Plans",
        about: "What you sell.",
        words: &["plan", "plans", "product", "products", "type", "types", "package", "packages"],
    },
    SubjectSpec {
        subject: Subject::Clubs,
        label: "Clubs",
        about: "Your locations.",
        words: &["club", "clubs", "location", "locations", "facility", "facilities", "site", "sites", "center", "centers", "branch", "branches"],
    },
    SubjectSpec {
        subject: Subject::Companies,
        label: "Companies",
        about: "Companies that pay for memberships.",
        words: &["company", "companies", "corporate", "corporates", "employer", "employers", "organisation", "organisations"],
    },
    SubjectSpec {
        subject: Subject::Payers,
        label: "Who shares a bill",
        about: "One row for each person or company that pays a part of a membership.",
        words: &["payer", "payers", "sponsor", "sponsors", "sponsorship", "sponsorships", "split", "splits", "share", "shares"],
    },
    SubjectSpec {
        subject: Subject::Balances,
        label: "Balances",
        about: "What people owe or have in credit.",
        words: &["balance", "balances", "receivable", "receivables", "aging", "owed", "debt", "credit", "credits"],
    },
    SubjectSpec { subject: Subject::Notes, label: "Notes", about: "What staff wrote about people.", words: &["note", "notes", "comment", "comments"] },
    SubjectSpec {
        subject: Subject::PaymentMethods,
        label: "Stored cards and bank accounts",
        about: "The payment provider's references, never the numbers themselves.",
        words: &["token", "tokens", "card", "cards", "methods", "method", "mandate", "mandates", "wallet", "stored"],
    },
    SubjectSpec {
        subject: Subject::Payments,
        label: "Payments",
        about: "What was taken before, and what was turned down. The last run is held against Harbor's.",
        words: &["payment", "payments", "transaction", "transactions", "settlement", "settlements", "receipt", "receipts", "collections"],
    },
    SubjectSpec {
        subject: Subject::Invoices,
        label: "Bills",
        about: "Bills made before, open ones and paid ones.",
        words: &["invoice", "invoices", "bill", "bills", "installment", "installments", "instalments"],
    },
    SubjectSpec {
        subject: Subject::PriceChanges,
        label: "Free periods and coming prices",
        about: "A price that is different for some time, or from some day on.",
        words: &["price", "prices", "discount", "discounts", "promotion", "promotions", "free", "changes"],
    },
    SubjectSpec {
        subject: Subject::Freezes,
        label: "Freezes",
        about: "One row for each time a membership is on hold.",
        words: &["freeze", "freezes", "hold", "holds", "pause", "pauses"],
    },
    SubjectSpec { subject: Subject::Ignore, label: "Do not bring over", about: "Harbor leaves this file alone.", words: &[] },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum FieldKind {
    Text,
    Date,
    Money,
    Email,
    Phone,
    /// One of a few words. Theirs are matched to ours.
    Choice,
}

pub struct Field {
    pub name: &'static str,
    pub label: &'static str,
    pub kind: FieldKind,
    /// Headings it usually has, in plain lower case words.
    pub words: &'static [&'static str],
}

const fn f(name: &'static str, label: &'static str, kind: FieldKind, words: &'static [&'static str]) -> Field {
    Field { name, label, kind, words }
}

use FieldKind::{Choice, Date, Email, Money, Phone, Text};

const PERSON_ID: Field = f(
    "person_id",
    "Member number",
    Text,
    &[
        "member id",
        "member number",
        "member no",
        "customer id",
        "customer number",
        "customer no",
        "person id",
        "client id",
        "client number",
        "contact id",
        "account id",
        "account number",
        "account no",
        "participant id",
        "user id",
        "profile id",
        "member",
        "customer",
    ],
);
const EMAIL: Field =
    f("email", "Email", Email, &["email", "email address", "e mail", "primary email", "email 1", "member email", "customer email", "home email"]);
const CLUB: Field = f(
    "club",
    "Club",
    Text,
    &[
        "club",
        "club name",
        "home club",
        "location",
        "location name",
        "home location",
        "facility",
        "facility name",
        "site",
        "center",
        "branch",
        "organization",
        "club id",
        "location id",
        "facility id",
        "home club id",
    ],
);

const MEMBERSHIP_ID: Field = f(
    "membership_id",
    "Membership number",
    Text,
    &[
        "membership id",
        "membership number",
        "membership no",
        "agreement id",
        "agreement number",
        "agreement no",
        "subscription id",
        "contract id",
        "contract number",
        "pass id",
    ],
);

const MEMBERSHIP: &[Field] = &[
    MEMBERSHIP_ID,
    f(
        "plan",
        "Plan",
        Text,
        &[
            "plan",
            "plan name",
            "membership",
            "membership type",
            "membership plan",
            "membership name",
            "member type",
            "agreement type",
            "subscription",
            "subscription name",
            "product",
            "product name",
            "package",
            "package name",
            "plan id",
            "membership type id",
            "pass",
            "pass type",
            "pass name",
            "contract type",
        ],
    ),
    f(
        "state",
        "Membership status",
        Choice,
        &[
            "membership status",
            "membership state",
            "agreement status",
            "subscription status",
            "subscription state",
            "contract status",
            "pass status",
            "status",
            "state of membership",
        ],
    ),
    f(
        "starts_on",
        "Membership start",
        Date,
        &[
            "start date",
            "start",
            "starts on",
            "membership start",
            "membership start date",
            "agreement start",
            "agreement start date",
            "begin date",
            "effective date",
            "activation date",
            "contract start",
            "contract start date",
            "valid from",
            "from date",
        ],
    ),
    f(
        "ends_on",
        "Membership end",
        Date,
        &[
            "end date",
            "end",
            "ends on",
            "membership end",
            "membership end date",
            "agreement end",
            "agreement end date",
            "expiration date",
            "expiration",
            "expiry date",
            "expires",
            "expires on",
            "cancel date",
            "cancellation date",
            "termination date",
            "contract end",
            "contract end date",
            "valid to",
            "valid until",
            "to date",
        ],
    ),
    f(
        "commitment_ends_on",
        "Commitment ends",
        Date,
        &["commitment end", "commitment end date", "obligation date", "obligation end", "minimum term end", "binding end date", "binding until"],
    ),
    f("notice_days", "Notice this member agreed to, in days", Text, &["notice days", "notice period", "cancellation notice", "days notice", "notice in days"]),
    f(
        "billed_through",
        "Billed through",
        Date,
        &["billed through", "billed until", "paid through", "paid thru", "paid until", "paid to", "billed to date", "paid through date"],
    ),
    f(
        "price",
        "Price",
        Money,
        &[
            "price",
            "amount",
            "monthly price",
            "monthly dues",
            "dues",
            "dues amount",
            "monthly amount",
            "monthly fee",
            "membership price",
            "membership fee",
            "rate",
            "recurring amount",
            "subscription price",
            "billing amount",
            "fee",
        ],
    ),
    f(
        "cadence",
        "How often it is billed",
        Choice,
        &[
            "billing frequency",
            "billing cadence",
            "billing cycle",
            "billing period",
            "frequency",
            "payment frequency",
            "billing interval",
            "interval",
            "term type",
        ],
    ),
    f(
        "payer_id",
        "Payer's number",
        Text,
        &[
            "payer id",
            "payer",
            "payer number",
            "paid by",
            "paid by id",
            "billing account",
            "billing contact id",
            "billing member id",
            "responsible party id",
            "other payer id",
        ],
    ),
    f(
        "frozen_from",
        "Freeze start",
        Date,
        &["freeze start", "freeze start date", "frozen from", "hold start", "hold start date", "suspend start", "freeze from"],
    ),
    f(
        "frozen_to",
        "Freeze end",
        Date,
        &["freeze end", "freeze end date", "frozen to", "frozen until", "hold end", "hold end date", "suspend end", "freeze to", "freeze until"],
    ),
    f(
        "method_id",
        "Stored card or bank account it is charged to",
        Text,
        &["payment method id", "payment agreement id", "payment agreement", "card id", "token id", "stored method id"],
    ),
];

const PEOPLE: &[Field] = &[
    f(
        "person_id",
        "Member number",
        Text,
        &[
            "id",
            "member id",
            "member number",
            "member no",
            "customer id",
            "customer number",
            "customer no",
            "person id",
            "client id",
            "client number",
            "contact id",
            "account id",
            "account number",
            "account no",
            "participant id",
            "user id",
            "profile id",
            "key",
            "external id",
            "record id",
        ],
    ),
    f("first_name", "First name", Text, &["first name", "first", "given name", "forename", "firstname", "member first name", "participant first name"]),
    f("last_name", "Last name", Text, &["last name", "last", "surname", "family name", "lastname", "member last name", "participant last name"]),
    f("full_name", "Full name", Text, &["name", "full name", "member name", "customer name", "client name", "participant name", "contact name", "member"]),
    f("preferred_name", "Preferred name", Text, &["preferred name", "nickname", "nick name", "goes by", "known as"]),
    f("birth_date", "Birth date", Date, &["birth date", "birthdate", "birthday", "date of birth", "dob", "born"]),
    EMAIL,
    f("email_2", "Second email", Email, &["email 2", "secondary email", "second email", "alternate email", "work email", "other email"]),
    f(
        "mobile",
        "Mobile phone",
        Phone,
        &["mobile", "mobile phone", "cell", "cell phone", "mobile number", "cell number", "cellphone", "phone mobile", "phone cell"],
    ),
    f("phone", "Phone", Phone, &["phone", "phone number", "telephone", "home phone", "primary phone", "phone 1", "phone home", "tel"]),
    f("work_phone", "Work phone", Phone, &["work phone", "phone work", "business phone", "phone 2", "office phone"]),
    f(
        "line1",
        "Address",
        Text,
        &["address", "address 1", "address1", "address line 1", "street", "street address", "home address", "addr 1", "mailing address"],
    ),
    f("line2", "Address, second line", Text, &["address 2", "address2", "address line 2", "apt", "apartment", "unit", "suite", "addr 2"]),
    f("city", "City", Text, &["city", "town", "home city"]),
    f("region", "State or region", Text, &["state", "province", "region", "state province", "county", "home state"]),
    f("postal_code", "Postal code", Text, &["zip", "zip code", "zipcode", "postal code", "postcode", "post code", "zip postal code"]),
    f("country", "Country", Text, &["country", "country code"]),
    CLUB,
    f("status", "Person status", Choice, &["member status", "customer status", "person status", "account status", "client status", "active", "is active"]),
    f(
        "joined_on",
        "Joined",
        Date,
        &[
            "join date",
            "joined",
            "joined on",
            "date joined",
            "member since",
            "customer since",
            "created",
            "created date",
            "date created",
            "created at",
            "signup date",
            "sign up date",
            "enrollment date",
        ],
    ),
    f("category", "Category", Text, &["category", "person type", "customer type", "group", "segment"]),
    f(
        "card_number",
        "Entry card or barcode",
        Text,
        &["barcode", "bar code", "card number", "key tag", "keytag", "tag number", "access card", "scan code", "badge", "badge number", "fob", "check in code"],
    ),
    f(
        "family_id",
        "Family number",
        Text,
        &["family id", "family number", "household id", "household number", "household", "family", "group id", "family account", "family account id"],
    ),
    f("family_name", "Family's name", Text, &["household name", "family account name", "family group name"]),
    f(
        "family_role",
        "Role in the family",
        Choice,
        &["family role", "household role", "relationship", "relation", "role", "relationship to primary", "member role"],
    ),
    f(
        "guardian_id",
        "Parent's member number",
        Text,
        &["guardian id", "parent id", "primary member id", "head of household id", "parent member id", "guardian", "parent", "primary id", "parent account id"],
    ),
    f(
        "balance",
        "Balance",
        Money,
        &["balance", "account balance", "balance due", "amount due", "amount owed", "outstanding balance", "outstanding", "past due", "current balance"],
    ),
];

const PLANS: &[Field] = &[
    f("plan_id", "Plan number", Text, &["id", "plan id", "product id", "membership type id", "package id", "code", "sku", "product code", "plan code"]),
    f("name", "Name", Text, &["name", "plan name", "product name", "membership type", "title", "package name", "plan", "product"]),
    f("description", "Description", Text, &["description", "details", "notes", "summary"]),
    f(
        "cadence",
        "How often it is billed",
        Choice,
        &["billing frequency", "billing cadence", "billing cycle", "billing period", "frequency", "interval", "period", "term type"],
    ),
    f(
        "commitment_months",
        "Commitment in months",
        Text,
        &["commitment", "commitment months", "minimum term", "term months", "contract length", "term", "minimum months"],
    ),
    f("notice_days", "Notice in days", Text, &["notice", "notice days", "notice period", "cancellation notice"]),
    f("people_covered", "People covered", Text, &["people covered", "max members", "members included", "max people", "number of people"]),
];

const CLUBS: &[Field] = &[
    f("club_id", "Club number", Text, &["id", "club id", "location id", "facility id", "site id", "club number", "code", "number"]),
    f("name", "Name", Text, &["name", "club name", "location name", "facility name", "site name", "club", "location", "facility"]),
    f("time_zone", "Time zone", Text, &["time zone", "timezone", "tz"]),
    f("currency", "Currency", Text, &["currency", "currency code"]),
    f("country", "Country", Text, &["country", "country code"]),
];

const COMPANIES: &[Field] = &[
    f(
        "company_id",
        "Company number",
        Text,
        &["id", "company id", "company number", "company no", "corporate id", "employer id", "account number", "code", "number"],
    ),
    f("name", "Name", Text, &["name", "company name", "company", "corporate name", "employer", "employer name", "organisation"]),
    f("tax_number", "Tax number", Text, &["tax number", "tax id", "vat number", "vat id", "ein"]),
    f("address", "Billing address", Text, &["address", "billing address", "invoice address"]),
    f("contact_name", "Contact", Text, &["contact", "contact name", "contact person"]),
    f("email", "Contact's email", Email, &["email", "email address", "contact email"]),
    f("bill_email", "Email for bills", Email, &["billing email", "invoice email", "bill email", "accounts email"]),
    f("terms_days", "Days to pay", Text, &["terms", "payment terms", "terms days", "days to pay", "net days"]),
    f("po_number", "Order number", Text, &["po number", "po", "purchase order", "order number"]),
];

const PAYERS: &[Field] = &[
    f("payer_row_id", "Row number", Text, &["id", "row id", "split id", "share id", "sponsorship id", "record id"]),
    f(
        "membership_id",
        "Membership number",
        Text,
        &[
            "membership id",
            "membership number",
            "membership no",
            "agreement id",
            "agreement number",
            "agreement no",
            "subscription id",
            "contract id",
            "contract number",
        ],
    ),
    f(
        "person_id",
        "Payer's member number",
        Text,
        &[
            "payer id",
            "payer",
            "payer number",
            "paid by",
            "paid by id",
            "member id",
            "member number",
            "customer id",
            "customer number",
            "person id",
            "client id",
        ],
    ),
    EMAIL,
    f("company_id", "Company number", Text, &["company id", "company number", "company no", "corporate id", "employer id", "sponsor id"]),
    f("company", "Company", Text, &["company", "company name", "employer", "sponsor", "sponsor name", "corporate", "corporate name"]),
    f("pays", "What they pay", Choice, &["pays", "share type", "split type", "sponsorship type", "payment type", "type", "kind"]),
    f("amount", "Amount", Money, &["amount", "share amount", "sponsored amount", "fixed amount", "part", "contribution"]),
    f("percent", "Percent", Text, &["percent", "percentage", "share percent", "sponsored percent", "sponsorship percentage", "pct", "share"]),
    f("starts_on", "First day", Date, &["start date", "start", "starts on", "valid from", "from date", "effective date"]),
    f("ends_on", "Last day", Date, &["end date", "end", "ends on", "valid to", "valid until", "to date", "expires"]),
    f("note", "Note", Text, &["note", "notes", "comment", "reason"]),
];

const BALANCES: &[Field] = &[
    PERSON_ID,
    EMAIL,
    CLUB,
    f(
        "balance",
        "Balance",
        Money,
        &[
            "balance",
            "account balance",
            "balance due",
            "amount due",
            "amount owed",
            "amount",
            "outstanding balance",
            "outstanding",
            "past due",
            "total",
            "total due",
            "credit",
            "owed",
        ],
    ),
    f("as_of", "As of", Date, &["as of", "date", "balance date", "as of date"]),
];

const NOTES: &[Field] = &[
    f("note_id", "Note number", Text, &["id", "note id", "comment id"]),
    PERSON_ID,
    EMAIL,
    f("body", "Note", Text, &["note", "notes", "comment", "comments", "body", "text", "message", "content", "details"]),
    f("author", "Written by", Text, &["author", "written by", "created by", "staff", "employee", "user", "entered by", "staff name"]),
    f(
        "written_at",
        "Written on",
        Date,
        &["date", "created", "created at", "created on", "note date", "written on", "date created", "entered on", "timestamp", "time"],
    ),
];

const METHOD_KIND: Field = f(
    "method_kind",
    "Card or bank",
    Choice,
    &["method type", "payment type", "payment method type", "payment method", "method", "kind", "type", "tender", "tender type"],
);
const PROVIDER: Field = f("provider", "Payment provider", Text, &["provider", "payment provider", "gateway", "processor", "payment processor", "psp"]);
const MERCHANT_ACCOUNT: Field =
    f("merchant_account", "Merchant account", Text, &["merchant account", "merchant account code", "merchant", "merchant id", "merchant code"]);
const PERIOD_FROM: Field =
    f("period_from", "Pays from", Date, &["period from", "period start", "period start date", "billing period start", "service from", "from date", "from"]);
const PERIOD_TO: Field = f("period_to", "Pays to", Date, &["period to", "period end", "period end date", "billing period end", "service to", "to date", "to"]);

const PAYMENT_METHODS: &[Field] = &[
    f(
        "method_id",
        "Its number in the old system",
        Text,
        &["id", "payment agreement id", "payment method id", "agreement id", "method id", "token id", "card id"],
    ),
    PERSON_ID,
    EMAIL,
    CLUB,
    f(
        "payer_ref",
        "Shopper reference",
        Text,
        &[
            "shopper reference",
            "payer reference",
            "payer ref",
            "customer reference",
            "provider customer id",
            "gateway customer id",
            "customer profile id",
            "shopper",
        ],
    ),
    f(
        "token_ref",
        "The provider's reference for it",
        Text,
        &[
            "stored payment method id",
            "recurring detail reference",
            "stored method",
            "token ref",
            "token",
            "payment token",
            "card token",
            "token reference",
            "recurring reference",
            "provider reference",
            "gateway token",
            "mandate reference",
        ],
    ),
    PROVIDER,
    METHOD_KIND,
    f("label", "Brand", Text, &["brand", "card brand", "card type", "label", "bank name", "variant", "payment method variant"]),
    f(
        "last_four",
        "Last four digits",
        Text,
        &["last four", "last 4", "last 4 digits", "last four digits", "card last four", "ending", "card ending", "card summary"],
    ),
    f(
        "expires_on",
        "Expires",
        Date,
        &["expiry date", "expiry", "expires", "expires on", "expiration date", "expiration", "card expiry", "card expiration", "exp date", "exp"],
    ),
    f("is_default", "The usual one", Choice, &["is default", "default", "primary", "is primary", "preferred", "active default"]),
    f(
        "agreed_on",
        "The payer agreed on",
        Date,
        &["agreed on", "signed on", "mandate date", "consent date", "created", "created on", "created at", "creation date", "date added", "added on"],
    ),
    f("ended_on", "Stopped on", Date, &["ended on", "end date", "stopped on", "removed on", "deleted on", "deactivated on", "revoked on", "cancelled on"]),
    MERCHANT_ACCOUNT,
];

const PAYMENTS: &[Field] = &[
    f("payment_id", "Payment number", Text, &["id", "payment id", "transaction id", "payment number", "transaction number", "receipt number"]),
    PERSON_ID,
    EMAIL,
    CLUB,
    MEMBERSHIP_ID,
    f("invoice_id", "Bill number", Text, &["invoice id", "bill id", "invoice number", "invoice"]),
    f(
        "paid_on",
        "Paid on",
        Date,
        &[
            "paid on",
            "payment date",
            "transaction date",
            "date",
            "charged on",
            "charge date",
            "collected on",
            "due date",
            "created",
            "created at",
            "booking date",
        ],
    ),
    PERIOD_FROM,
    PERIOD_TO,
    METHOD_KIND,
    f("cause", "Why it was taken", Choice, &["cause", "source", "origin", "channel", "payment source", "transaction source"]),
    f("result", "What became of it", Choice, &["result", "status", "payment status", "transaction status", "state", "outcome"]),
    f("amount", "Amount", Money, &["amount", "payment amount", "total", "amount paid", "charged amount", "transaction amount", "gross"]),
    f("refunded", "Given back", Money, &["refunded", "refunded amount", "amount refunded", "refund amount", "refund"]),
    f("method_id", "Stored card or bank account it was charged to", Text, &["payment method id", "payment agreement id", "token id", "card id"]),
    PROVIDER,
    f(
        "payment_ref",
        "The provider's reference",
        Text,
        &[
            "psp reference",
            "payment reference",
            "provider reference",
            "gateway reference",
            "gateway transaction id",
            "processor reference",
            "payment ref",
            "reference",
        ],
    ),
    MERCHANT_ACCOUNT,
    f("dispute", "Dispute", Choice, &["dispute", "dispute status", "chargeback", "chargeback status"]),
];

const INVOICES: &[Field] = &[
    f("invoice_id", "Bill number", Text, &["id", "invoice id", "bill id", "invoice number", "bill number", "number", "document number"]),
    PERSON_ID,
    EMAIL,
    CLUB,
    MEMBERSHIP_ID,
    f("description", "What it was for", Text, &["description", "text", "item", "details", "memo"]),
    f("issued_on", "Date", Date, &["invoice date", "issued on", "date", "bill date", "created", "issue date", "entry date"]),
    f("due_on", "Due on", Date, &["due date", "due on", "due", "payment due"]),
    PERIOD_FROM,
    PERIOD_TO,
    f("amount", "Amount", Money, &["amount", "total", "invoice total", "invoice amount", "total amount", "gross"]),
    f("open", "Still to be paid", Money, &["open", "open amount", "balance", "outstanding", "amount due", "remaining", "unpaid", "unsettled amount"]),
];

const PRICE_CHANGES: &[Field] = &[
    f("change_id", "Its number", Text, &["id", "price id", "change id", "discount id"]),
    MEMBERSHIP_ID,
    f("starts_on", "From", Date, &["start date", "from date", "from", "start", "valid from", "effective date", "starts on"]),
    f("ends_on", "To", Date, &["end date", "to date", "to", "end", "valid to", "ends on", "until"]),
    f("price", "Price in that time", Money, &["price", "amount", "new price", "new amount", "discounted price"]),
    f("reason", "Why", Text, &["reason", "description", "type", "note", "comment", "name"]),
];

const FREEZES: &[Field] = &[
    f("freeze_id", "Its number", Text, &["id", "freeze id", "hold id"]),
    MEMBERSHIP_ID,
    f("starts_on", "From", Date, &["start date", "from date", "from", "start", "freeze start", "freeze start date", "starts on"]),
    f("ends_on", "To", Date, &["end date", "to date", "to", "end", "freeze end", "freeze end date", "ends on", "until"]),
    f("reason", "Why", Text, &["reason", "description", "type", "note", "comment"]),
];

/// What a column of such a table can be.
pub fn fields(subject: Subject) -> Vec<&'static Field> {
    match subject {
        Subject::People => PEOPLE.iter().chain(MEMBERSHIP).collect(),
        Subject::Memberships => [&PERSON_ID, &EMAIL, &CLUB].into_iter().chain(MEMBERSHIP).collect(),
        Subject::Plans => PLANS.iter().collect(),
        Subject::Clubs => CLUBS.iter().collect(),
        Subject::Companies => COMPANIES.iter().collect(),
        Subject::Payers => PAYERS.iter().collect(),
        Subject::Balances => BALANCES.iter().collect(),
        Subject::Notes => NOTES.iter().collect(),
        Subject::PaymentMethods => PAYMENT_METHODS.iter().collect(),
        Subject::Payments => PAYMENTS.iter().collect(),
        Subject::Invoices => INVOICES.iter().collect(),
        Subject::PriceChanges => PRICE_CHANGES.iter().collect(),
        Subject::Freezes => FREEZES.iter().collect(),
        Subject::Ignore => Vec::new(),
    }
}

pub fn field(subject: Subject, name: &str) -> Option<&'static Field> {
    fields(subject).into_iter().find(|f| f.name == name)
}

/// Our words for a choice, each with what it is called on screen and theirs that mean it.
pub fn choices(field: &str) -> &'static [(&'static str, &'static str, &'static [&'static str])] {
    match field {
        "status" => &[
            ("active", "Active", &["active", "yes", "true", "1", "current", "member", "a", "open", "enabled", "ok"]),
            (
                "closed",
                "Closed",
                &["closed", "inactive", "no", "false", "0", "former", "i", "disabled", "archived", "deleted", "terminated", "cancelled", "canceled", "expired"],
            ),
        ],
        "state" => &[
            ("active", "Active", &["active", "current", "ok", "open", "paid", "live", "enabled", "good standing", "in good standing", "a", "yes", "true"]),
            ("frozen", "Frozen", &["frozen", "freeze", "on hold", "hold", "paused", "suspended", "on freeze", "medical freeze"]),
            ("pending", "Not started", &["pending", "future", "not started", "upcoming", "presale", "pre sale", "scheduled", "new"]),
            (
                "ended",
                "Ended",
                &["ended", "expired", "cancelled", "canceled", "terminated", "inactive", "closed", "former", "completed", "lapsed", "no", "false"],
            ),
        ],
        "pays" => &[
            ("amount", "A fixed amount", &["amount", "fixed", "fixed amount", "money", "flat"]),
            ("percent", "A percent", &["percent", "percentage", "pct", "share"]),
            ("rest", "What is left", &["rest", "remainder", "remaining", "balance", "full", "all", "everything"]),
        ],
        "cadence" => &[
            ("monthly", "Every month", &["monthly", "month", "1 month", "every month", "per month", "m", "mo", "recurring monthly"]),
            ("yearly", "Every year", &["yearly", "annual", "annually", "year", "12 months", "1 year", "per year", "y", "every year"]),
            ("once", "Once", &["once", "one time", "onetime", "single", "paid in full", "pif", "prepaid", "none", "non recurring"]),
        ],
        "method_kind" => &[
            (
                "card",
                "Card",
                &[
                    "card",
                    "credit card",
                    "debit card",
                    "creditcard",
                    "credit",
                    "debit",
                    "cc",
                    "visa",
                    "mastercard",
                    "mc",
                    "amex",
                    "american express",
                    "discover",
                    "scheme",
                ],
            ),
            (
                "bank",
                "Bank debit",
                &["bank", "ach", "bank account", "direct debit", "eft", "sepa", "sepadirectdebit", "checking", "savings", "e check", "echeck"],
            ),
            ("cash", "Cash", &["cash"]),
            ("check", "Check", &["check", "cheque"]),
            ("other", "Something else", &["other", "gift card", "voucher", "wire", "transfer"]),
        ],
        "result" => &[
            (
                "paid",
                "Paid",
                &["paid", "success", "successful", "succeeded", "settled", "captured", "authorised", "authorized", "approved", "completed", "done", "ok"],
            ),
            ("declined", "Turned down", &["declined", "refused", "failed", "failure", "rejected", "error", "returned", "insufficient funds"]),
            ("pending", "On its way", &["pending", "sent", "requested", "received", "in progress", "processing", "submitted"]),
        ],
        "cause" => &[
            (
                "recurring",
                "The regular run",
                &["recurring", "run", "billing run", "subscription", "contauth", "automatic", "auto", "autopay", "batch", "scheduled"],
            ),
            ("joining", "On joining", &["joining", "join", "signup", "sign up", "enrollment", "new sale", "first payment"]),
            ("desk", "At the desk", &["desk", "front desk", "in person", "pos", "terminal", "register", "in club", "counter"]),
            ("other", "Something else", &["other", "online", "web", "website", "manual", "app", "ecommerce"]),
        ],
        "is_default" => {
            &[("yes", "Yes", &["yes", "true", "1", "y", "default", "primary", "active"]), ("no", "No", &["no", "false", "0", "n", "secondary", "inactive"])]
        }
        "dispute" => &[
            ("open", "Open", &["open", "pending", "in progress", "new", "yes", "true", "notified"]),
            ("won", "Won", &["won", "reversed", "defended"]),
            ("lost", "Lost", &["lost", "accepted", "charged back", "chargeback"]),
            ("none", "None", &["none", "no", "false"]),
        ],
        "family_role" => &[
            (
                "primary",
                "Head of the family",
                &[
                    "primary",
                    "head",
                    "head of household",
                    "self",
                    "main",
                    "owner",
                    "account holder",
                    "parent",
                    "mother",
                    "father",
                    "guardian",
                    "primary member",
                ],
            ),
            ("partner", "Partner", &["partner", "spouse", "husband", "wife", "secondary", "secondary member", "co owner", "domestic partner"]),
            ("child", "Child", &["child", "son", "daughter", "dependent", "dependant", "kid", "minor", "junior", "youth", "stepchild"]),
            ("other", "Someone else", &["other", "relative", "grandparent", "grandchild", "sibling", "brother", "sister", "nanny", "caregiver", "add on"]),
        ],
        _ => &[],
    }
}

/// "MembershipStart_Date " and "membership start date" are the same heading.
pub(super) fn plain(heading: &str) -> String {
    let mut out = String::new();
    let mut before = ' ';
    for c in heading.chars() {
        if c == '#' {
            out.push_str(" number ");
            before = ' ';
            continue;
        }
        if c.is_alphanumeric() {
            if (c.is_uppercase() && before.is_lowercase()) || (c.is_ascii_digit() && before.is_alphabetic()) {
                out.push(' ');
            }
            out.extend(c.to_lowercase());
        } else if !out.ends_with(' ') {
            out.push(' ');
        }
        before = c;
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A plain heading with its short forms written out and one word for each thing, for comparing two of them.
pub(super) fn common(plain: &str) -> String {
    fn word(w: &str) -> &str {
        match w {
            "no" | "num" | "nbr" | "nr" | "id" | "ref" | "code" => "number",
            "acct" | "acc" => "account",
            "bal" => "balance",
            "addr" => "address",
            "ph" | "tel" | "telephone" | "phones" => "phone",
            "dt" | "day" => "date",
            "freq" => "frequency",
            "customer" | "client" | "patron" | "participant" | "person" | "cust" | "mbr" | "mem" => "member",
            "agreement" | "contract" | "subscription" | "mship" => "membership",
            "package" | "pkg" | "product" => "plan",
            "dues" | "fee" | "rate" | "cost" | "charge" => "price",
            "commenced" | "commences" | "commencement" | "commence" | "begin" | "began" | "begins" | "beginning" | "started" | "starts" => "start",
            "expiry" | "expires" | "expired" | "expiration" | "finish" | "ended" | "ends" | "termination" => "end",
            other => other,
        }
    }
    plain.split(' ').map(word).filter(|w| !matches!(*w, "date" | "the" | "of" | "on")).collect::<Vec<_>>().join(" ")
}
