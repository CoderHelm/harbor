# A stand-in for a list of balance transactions, 100 to a page, each with its charge, as large as such an answer is.
import json, sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import urlparse, parse_qs

N = int(sys.argv[1])


def item(n):
    pay, charge = f"pi_3Q{n:022d}", f"ch_3Q{n:022d}"
    source = {
        "id": charge, "object": "charge", "amount": 12900, "amount_captured": 12900, "amount_refunded": 0, "application": None, "application_fee": None,
        "application_fee_amount": None, "balance_transaction": f"txn_{n}", "billing_details": {"address": {"city": None, "country": "US", "line1": None, "line2": None, "postal_code": "10001", "state": None, "tax_id": None}, "email": None, "name": None, "phone": None},
        "calculated_statement_descriptor": "TIDEWATER", "captured": True, "created": 1798000000 + n, "currency": "usd", "customer": f"cus_{n:014d}", "description": None, "destination": None, "dispute": None, "disputed": False,
        "failure_balance_transaction": None, "failure_code": None, "failure_message": None, "fraud_details": {}, "invoice": None, "livemode": True, "metadata": {"reference": f"00000000-0000-7000-8000-{n:012d}"}, "on_behalf_of": None, "order": None,
        "outcome": {"advice_code": None, "network_advice_code": None, "network_decline_code": None, "network_status": "approved_by_network", "reason": None, "risk_level": "normal", "risk_score": 12, "seller_message": "Payment complete.", "type": "authorized"},
        "paid": True, "payment_intent": pay, "payment_method": f"pm_1Q{n:022d}",
        "payment_method_details": {"card": {"amount_authorized": 12900, "authorization_code": "123456", "brand": "visa", "checks": {"address_line1_check": None, "address_postal_code_check": "pass", "cvc_check": None}, "country": "US", "exp_month": 12, "exp_year": 2039,
            "extended_authorization": {"status": "disabled"}, "fingerprint": "Xt5EWLLDS7FJjR1c", "funding": "credit", "incremental_authorization": {"status": "unavailable"}, "installments": None, "last4": "4242", "mandate": None, "multicapture": {"status": "unavailable"},
            "network": "visa", "network_token": {"used": False}, "network_transaction_id": "123456789012345", "overcapture": {"maximum_amount_capturable": 12900, "status": "unavailable"}, "regulated_status": "unregulated", "three_d_secure": None, "wallet": None}, "type": "card"},
        "radar_options": {}, "receipt_email": None, "receipt_number": None, "receipt_url": "https://pay.example.com/receipts/payment/" + "a" * 120, "refunded": False, "review": None, "shipping": None, "source": None, "source_transfer": None,
        "statement_descriptor": None, "statement_descriptor_suffix": None, "status": "succeeded", "transfer_data": None, "transfer_group": None,
    }
    return {"id": f"txn_{n}", "object": "balance_transaction", "amount": 12900, "available_on": 1798100000, "balance_type": "payments", "created": 1798000000 + n, "currency": "usd", "description": None, "exchange_rate": None, "fee": 345,
            "fee_details": [{"amount": 345, "application": None, "currency": "usd", "description": "Processing fees", "type": "stripe_fee"}], "net": 12555, "reporting_category": "charge", "source": source, "status": "available", "type": "charge"}


def settlement():
    out = ["Company Account,Merchant Account,Psp Reference,Merchant Reference,Payment Method,Creation Date,TimeZone,Type,Modification Reference,Gross Currency,Gross Debit (GC),Gross Credit (GC),Exchange Rate,Net Currency,Net Debit (NC),Net Credit (NC),Commission (NC),Markup (NC),Scheme Fees (NC),Interchange (NC),Payment Method Variant,Modification Merchant Reference,Batch Number"]
    for n in range(N):
        out.append(f"Tidewater,TidewaterCards,PSP{n:013d},00000000-0000-7000-8000-{n:012d},visa,2026-12-01 04:00:00,EST,Settled,MOD{n:013d},USD,,129.00,1,USD,,125.55,,0.60,0.15,2.70,visacredit,,7")
    out.append(f"Tidewater,TidewaterCards,,,,2026-12-02 04:00:00,EST,MerchantPayout,,USD,,,1,USD,{125.55 * N:.2f},,,,,,,,7")
    return ("\n".join(out) + "\n").encode()


class H(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *a):
        pass

    def do_GET(self):
        u = urlparse(self.path); q = parse_qs(u.query)
        if u.path.endswith(".csv"):
            return self.reply(settlement(), "text/csv")
        if u.path.endswith("/payouts"):
            out = {"object": "list", "data": [{"id": "po_1", "object": "payout", "amount": 12555 * N, "arrival_date": 1798200000, "currency": "usd", "status": "paid"}], "has_more": False}
        else:
            after = q.get("starting_after", ["txn_-1"])[0]
            first = int(after[4:]) + 1
            out = {"object": "list", "data": [item(n) for n in range(first, min(first + 100, N))], "has_more": first + 100 < N}
        body = json.dumps(out, indent=2).encode()
        self.reply(body, "application/json")

    def reply(self, body, kind):
        self.send_response(200); self.send_header("Content-Type", kind); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)


print("the file has", len(settlement()), "bytes")
print("one line is", len(json.dumps(item(1), indent=2)), "bytes as it is sent")
sys.stdout.flush()
ThreadingHTTPServer(("127.0.0.1", 9100), H).serve_forever()
