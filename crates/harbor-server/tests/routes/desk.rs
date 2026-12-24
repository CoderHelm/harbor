use serde_json::{Value, json};

use super::Asks::{Any, Both, ItsOwnKey, May, Nothing};
use super::Where::{Every, Its, Named};
use super::{NOBODY, Route, none, person};

pub fn routes() -> Vec<Route> {
    [desk(), documents(), messages()].into_iter().flatten().collect()
}

fn at(club: &str) -> Value {
    Value::from(format!("club_id={club}"))
}

fn desk() -> Vec<Route> {
    let item = json!({ "club_id": NOBODY, "name": "x", "barcodes": [], "price_minor": 30, "tax_rate": 30, "counted": true });
    vec![
        ("scan", May("desk.use", Named), json!({ "club_id": NOBODY, "text": "x" })),
        ("findAtDesk", May("desk.use", Named), Value::from(format!("club_id={NOBODY}&text=x"))),
        ("readDeskCard", May("desk.use", Named), at(NOBODY)),
        ("listEntries", May("desk.use", Its), none()),
        ("recordEntry", May("desk.use", Named), json!({ "club_id": NOBODY, "person_id": NOBODY, "let_in": true })),
        ("undoEntry", May("desk.use", Its), none()),
        ("listGuests", May("desk.use", Named), at(NOBODY)),
        ("addGuest", May("desk.use", Named), json!({ "club_id": NOBODY, "host_person_id": NOBODY, "name": "x" })),
        ("cancelGuest", May("desk.use", Its), none()),
        ("finishDeskNote", May("desk.use", Its), none()),
        ("readFloor", May("desk.use", Named), at(NOBODY)),
        ("listDeskPlans", May("desk.use", Named), at(NOBODY)),
        ("takeWaiting", May("desk.use", Named), json!({ "club_id": NOBODY })),
        ("leaveWaiting", May("desk.use", Named), json!({ "club_id": NOBODY, "person_id": NOBODY })),
        ("lendItem", May("desk.use", Named), json!({ "club_id": NOBODY, "person_id": NOBODY, "item": "x" })),
        ("takeLoanBack", May("desk.use", Its), none()),
        (
            "chargeAtDesk",
            person(May("desk.use", Named)),
            json!({ "club_id": NOBODY, "person_id": NOBODY, "method_id": NOBODY, "amount_minor": 30, "owed_minor": 30 }),
        ),
        ("readPhoto", Any(&["desk.use", "people.read"]), none()),
        ("setPhoto", May("desk.use", Its), none()),
        ("readEntryCode", May("desk.use", Its), none()),
        ("listCards", May("desk.use", Its), none()),
        ("addCard", May("desk.use", Its), json!({ "value": "x" })),
        ("endCard", May("desk.use", Its), json!({ "value": "x", "reason": "x" })),
        ("readEntryRules", May("access.manage", Named), at(NOBODY)),
        (
            "changeEntryRules",
            May("access.manage", Named),
            json!({ "club_id": NOBODY, "code_seconds": 30, "allow_list_hours": 30, "guest_passes_month": 2, "version": 1 }),
        ),
        ("listPlanAccess", May("access.manage", Its), none()),
        ("changePlanAccess", May("access.manage", Every), json!({ "stretches": [] })),
        ("listPoints", May("desk.use", Its), none()),
        ("addPoint", May("access.manage", Named), json!({ "club_id": NOBODY, "name": "x", "kind": "desk" })),
        ("closePoint", May("access.manage", Its), none()),
        ("listMachines", May("access.manage", Its), none()),
        ("addMachine", May("access.manage", Its), json!({ "point_id": NOBODY, "name": "x", "kind": "x" })),
        ("makePairCode", May("access.manage", Its), none()),
        ("switchOffMachine", May("access.manage", Its), json!({ "reason": "x" })),
        // A machine shows the key it got when it was paired.
        ("pairMachine", ItsOwnKey, json!({ "code": "x" })),
        ("machineCheck", ItsOwnKey, json!({ "text": "x" })),
        ("sendMachineEntries", ItsOwnKey, json!({ "entries": [] })),
        ("readAllowList", ItsOwnKey, none()),
        ("sendMachineReport", ItsOwnKey, json!({ "program_version": "x", "platform": "x", "devices": [] })),
        ("listPayMethods", May("desk.use", Named), at(NOBODY)),
        ("choosePayMethods", May("access.manage", Named), json!({ "club_id": NOBODY, "methods": [] })),
        ("sell", May("desk.use", Named), json!({ "club_id": NOBODY, "lines": [], "payments": [] })),
        ("listPacksForSale", May("desk.use", Named), at(NOBODY)),
        ("returnSale", person(May("desk.use", Its)), json!({ "lines": [], "reason": "x", "payments": [] })),
        ("takeDeskPayment", May("desk.use", Named), json!({ "club_id": NOBODY, "person_id": NOBODY, "payments": [] })),
        ("listSales", May("desk.use", Its), none()),
        ("readSale", May("desk.use", Its), none()),
        ("listDrawers", May("desk.use", Named), at(NOBODY)),
        ("openDrawer", May("desk.use", Its), json!({ "point_id": NOBODY, "float_minor": 30 })),
        ("countDrawer", May("desk.use", Its), json!({ "counted_minor": 30 })),
        ("listStock", May("desk.use", Named), at(NOBODY)),
        ("addItem", May("desk.use", Named), item.clone()),
        ("changeItem", May("desk.use", Named), item),
        ("retireItem", May("desk.use", Every), none()),
        ("listMovements", May("desk.use", Named), at(NOBODY)),
        ("moveStock", May("desk.use", Named), json!({ "club_id": NOBODY, "kind": "delivery", "quantity": 30 })),
    ]
}

fn documents() -> Vec<Route> {
    vec![
        ("listDocumentTemplates", May("documents.read", Its), none()),
        ("readDocumentTemplate", May("documents.read", Its), none()),
        ("addDocumentTemplate", May("documents.write", Every), json!({ "name": "x", "kind": "waiver", "title": "x", "body": "x" })),
        ("saveDraft", May("documents.write", Every), json!({ "title": "x", "body": "x" })),
        ("previewPublish", May("documents.read", Every), none()),
        ("publishTemplate", May("documents.write", Every), none()),
        ("callOffPaper", May("documents.write", Every), json!({ "number": 1 })),
        ("askPaperApproval", May("documents.write", Every), json!({})),
        ("answerPaperApproval", person(May("documents.write", Every)), json!({ "approved": true })),
        ("readPaperApproval", May("documents.read", Its), none()),
        ("changePaperApproval", Both("documents.write", "settings.manage"), json!({ "second_person": true, "version": 1 })),
        ("retireTemplate", May("documents.write", Every), none()),
        ("listRequirements", May("documents.read", Its), none()),
        ("addRequirement", May("documents.write", Named), json!({ "template_id": NOBODY, "club_id": NOBODY })),
        ("endRequirement", May("documents.write", Its), none()),
        ("listUnsigned", May("documents.read", Named), at(NOBODY)),
        ("listPapers", May("documents.read", Its), none()),
        ("readDocumentFile", May("documents.read", Its), none()),
        ("readHealthAnswers", May("health.read", Its), none()),
        ("addAttachment", May("documents.write", Its), json!("name=x.pdf")),
        ("readAttachment", May("documents.read", Its), none()),
        ("removeAttachment", May("documents.write", Its), json!({ "why": "x" })),
        ("listLetterRules", May("documents.read", Its), none()),
        ("addLetterRule", May("documents.write", Every), json!({ "event_type": "x", "template_id": NOBODY })),
        ("endLetterRule", May("documents.write", Every), none()),
        ("noteRightProof", May("documents.write", Its), json!({ "how": "x" })),
        ("takeBackDocument", May("documents.write", Its), json!({ "why": "x" })),
        ("recordSignedBefore", May("documents.write", Named), json!({ "club_id": NOBODY, "signed_in": "x", "papers": [] })),
        ("listKeepRules", May("documents.read", Its), none()),
        ("changeKeepRule", May("settings.manage", Every), json!({ "kind": "waiver", "years": 7, "by_itself": false, "version": 1 })),
        ("placeHold", May("settings.manage", Its), json!({ "why": "x" })),
        ("endHold", May("settings.manage", Every), none()),
        ("askToForgetPapers", Both("documents.write", "settings.manage"), json!({ "why": "x" })),
        ("agreeToForgetPapers", Both("documents.write", "settings.manage"), none()),
        ("stopForgettingPapers", Both("documents.write", "settings.manage"), none()),
        ("exportPerson", Both("export.read", "health.read"), none()),
        ("readAuditSeals", May("audit.read", Every), none()),
        ("readSigningRule", May("documents.read", Named), at(NOBODY)),
        (
            "changeSigningRule",
            May("settings.manage", Named),
            json!({ "club_id": NOBODY, "links_by_hand": true, "asks_code": false, "needs_proof": false, "version": 1 }),
        ),
        ("makeSignLink", May("documents.write", Its), json!({ "address": "x" })),
        // Whoever holds a link signs with it, and the link says who they are.
        ("openSignLink", ItsOwnKey, none()),
        ("sendSignCode", ItsOwnKey, none()),
        ("checkSignCode", ItsOwnKey, json!({ "code": "x" })),
        ("agreeToSignElectronically", ItsOwnKey, json!({ "agreed": true, "text": "x" })),
        ("signPaper", ItsOwnKey, json!({ "person_id": NOBODY, "template_version_id": NOBODY, "text_sha256": "x", "name": "x", "agreed": true })),
        ("readSignedCopy", ItsOwnKey, none()),
    ]
}

fn messages() -> Vec<Route> {
    let text = json!({ "subject": "x", "blocks": [] });
    vec![
        ("listMessageKinds", May("messages.send", Its), none()),
        ("changeMessageKind", May("messages.send", Every), json!({ "switched_on": false, "email": true, "sms": false, "any_hour": false, "version": 1 })),
        ("addMessageKind", May("messages.send", Every), json!({ "name": "x", "event_type": "x" })),
        ("endMessageKind", May("messages.send", Every), none()),
        ("readMessageText", May("messages.send", Named), at(NOBODY)),
        ("saveMessageDraft", May("messages.send", Named), json!({ "club_id": NOBODY, "language": "en", "text": text, "version": 1 })),
        ("publishMessageText", May("messages.send", Named), json!({ "club_id": NOBODY, "language": "en", "version": 1 })),
        ("bringBackMessageText", May("messages.send", Named), json!({ "club_id": NOBODY, "language": "en" })),
        ("callOffMessageText", May("messages.send", Named), json!({ "club_id": NOBODY, "language": "en", "number": 1 })),
        ("previewMessage", May("messages.send", Named), json!({ "club_id": NOBODY, "language": "en" })),
        ("sendTestMessage", person(May("messages.send", Named)), json!({ "club_id": NOBODY, "language": "en" })),
        ("listMessageAdapters", May("messages.send", Its), none()),
        ("addMessageAdapter", May("settings.manage", Every), json!({ "name": "x", "kind": "x" })),
        ("changeMessageAdapter", May("settings.manage", Every), json!({ "switched_on": false })),
        ("approveMessageLinks", person(May("settings.manage", Every)), json!({ "approved": true })),
        ("listConsents", May("people.read", Its), none()),
        ("addConsent", May("people.write", Its), json!({ "channel": "email", "purpose": "news", "agreed": true, "how": "x" })),
        ("listMessages", May("messages.send", Its), none()),
        ("readMessageSetup", May("messages.send", Its), none()),
        ("changeMessageSetup", May("settings.manage", Every), json!({ "links": {}, "language": "en", "version": 1 })),
        ("readMessageRule", May("messages.send", Named), at(NOBODY)),
        (
            // To begin or stop takes settings.manage at the club as well. tests/messages.rs asks for that.
            "changeMessageRule",
            May("messages.send", Named),
            json!({ "club_id": NOBODY, "quiet_from": "21:00:00", "quiet_until": "08:00:00", "most_a_day": 3, "price_days": 30, "version": 1 }),
        ),
        ("listWaitingPrices", May("messages.send", Its), none()),
        (
            "answerWaitingPrices",
            person(May("messages.send", Named)),
            json!({ "club_id": NOBODY, "send": true, "seen_at": "2030-01-01T00:00:00Z", "version": 1 }),
        ),
        ("readLanguage", May("people.read", Its), none()),
        ("changeLanguage", May("people.write", Its), json!({ "language": "en" })),
        ("listAddressStops", May("messages.send", Its), none()),
        ("liftAddressStop", May("messages.send", Its), json!({ "how": "x" })),
        ("readSenderCheck", May("messages.send", Its), none()),
        ("checkSender", May("settings.manage", Every), json!({})),
        // A provider signs what it tells, and a link in an email says whose news it stops.
        ("tellAboutMessage", ItsOwnKey, none()),
        ("readNewsStop", Nothing, none()),
        ("stopNews", Nothing, none()),
        ("listEventTypes", Any(&["webhooks.manage", "messages.send", "documents.read"]), none()),
        ("listWebhooks", May("webhooks.manage", Every), none()),
        ("readWebhook", May("webhooks.manage", Every), none()),
        ("addWebhook", May("webhooks.manage", Every), json!({ "name": "x", "url": "x" })),
        ("changeWebhook", May("webhooks.manage", Every), json!({ "name": "x", "url": "x" })),
        ("changeWebhookSecret", May("webhooks.manage", Every), none()),
        ("listWebhookDeliveries", May("webhooks.manage", Every), none()),
        ("readDelivery", May("webhooks.manage", Every), none()),
        ("resendDelivery", May("webhooks.manage", Every), none()),
        ("testWebhook", May("webhooks.manage", Every), none()),
    ]
}
