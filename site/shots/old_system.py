"""Writes the exports of an invented old system for Tidewater, an invented group of clubs.

    python3 old_system.py <new folder>

Nobody in it is real. The same day always gives the same files, with a few honest mistakes in them,
so the pictures on the site show Harbor doing real work on files it has not seen before.
"""
import datetime as dt
import pathlib
import random
import sys
import zipfile
from xml.sax.saxutils import escape

d = random.Random(46)
TODAY = dt.date.today()
FIRST = "Ada Anton Beatriz Caleb Clara Dario Delia Elif Esme Farah Felix Greta Hana Hugo Imani Ines Jonas Kai Keiko Lena Leo Linnea Mateo Mira Nadia Niko Noor Petra Quinn Rafael Rosa Sana Silas Soren Tala Uma Viktor Wren Yara Yusuf Zadie".split()
LAST = "Abara Almeida Ashdown Bellweather Brandt Calloway Castellan Dahl Demir Eastwick Ferreira Fenwick Galloway Hartley Ibarra Ito Jansen Kaplan Kowalczyk Larkspur Lindqvist Mbeki Moss Nakagawa Novak Oyelaran Pascoe Petrov Quill Rasmussen Sandoval Thorne Ueda Varga Whitlock Yilmaz".split()
STREETS = ["Lantern Street", "Pilot Lane", "Quay Road", "Saltbox Way", "Tern Avenue", "Windlass Court"]
CLUBS = ["Tidewater Harbour"] * 5 + ["Tidewater North Shore"] * 3 + ["Tidewater Lakeside"] * 2
PRICES = {"All Clubs": 189, "One Club": 129, "Family": 289, "Off Peak": 79, "Junior Swim Team": 145}
NOTES = ["Prefers a call to an email.", "Has a locker on the second floor.", "Training for a first triathlon in June.", "Lost a water bottle, blue with a white cap.", "Needs step free access to the pool."]

members, agreements, balances, notes = [], [], [], []
us = lambda day: f"{day.month}/{day.day}/{day.year}" if day else ""
ago = lambda days: TODAY - dt.timedelta(days=days)


def member(first, last, born, club, since, family="", relation="", parent="", email="", cell="", street="", key=""):
    no = 10_400 + len(members) * 3
    members.append([no, last, first, us(born), email, cell, street, "Tidewater" if street else "", f"{10_000 + d.randrange(900)}" if street else "", club, us(since), key, family, relation, parent, d.choice(["", "", "", f"B{d.randrange(200)}"])])
    return no


def agreement(no, kind, club, since, status="Current", until=None, payer="", price=None, hold=("", "")):
    agreements.append([f"A{70_000 + len(agreements) * 7}", no, kind, club, status, us(since), us(until), f"{price or PRICES[kind]:.2f}", "Monthly", payer, *hold])


def contact(first, last, n):
    return f"{first}.{last}{n}@example.com".lower(), f"({200 + d.randrange(700)}) 555-01{d.randrange(100):02}"


# The family the story follows.
home = "Tidewater Harbour"
joined = ago(1_204)
amara = member("Amara", "Okafor", dt.date(TODAY.year - 41, 5, 9), home, joined, "F2041", "Head", "", "amara.okafor@example.com", "(212) 555-0142", "18 Lantern Street", "TW1002041")
junia = member("Junia", "Okafor", dt.date(TODAY.year - 9, 3, 2), home, joined, "F2041", "Child", amara)
theo = member("Theo", "Okafor", dt.date(TODAY.year - 13, 10, 21), home, joined, "F2041", "Child", amara)
emeka = member("Emeka", "Okafor", dt.date(TODAY.year - 71, 1, 17), home, ago(410), email="emeka.okafor@example.com", cell="(212) 555-0187")
agreement(junia, "Junior Swim Team", home, ago(402), payer=amara)
agreement(theo, "One Club", home, ago(198), payer=amara, price=99)
notes.append([junia, "Allergic to latex. Swim caps are in the drawer under the desk.", "Front desk", us(ago(96))])

for n in range(430):
    last, club = d.choice(LAST), d.choice(CLUBS)
    since = ago(min(d.randrange(1_700), d.randrange(1_700)) + 20)
    family = f"F{2_100 + n}"
    shape = d.random()
    adults, children = (1, 0) if shape < .55 else (2, 0) if shape < .72 else (d.choice([1, 2, 2]), d.choice([1, 2, 2, 3]))
    several = adults + children > 1
    grown = []
    for a in range(adults):
        first = d.choice(FIRST)
        email, cell = contact(first, last, n)
        grown.append(member(first, last, ago(365 * d.randrange(24, 72) + d.randrange(365)), club, since, family if several else "", ("Head" if a == 0 else "Spouse") if several else "", "", email, cell if a == 0 or d.random() < .6 else "", f"{1 + d.randrange(240)} {d.choice(STREETS)}" if a == 0 else "", f"TW{1_003_000 + n * 7}" if a == 0 and d.random() < .8 else ""))
    young = [member(d.choice(FIRST), last, ago(365 * d.randrange(4, 17) + d.randrange(365)), club, since, family, "Child", grown[0]) for _ in range(children)]
    for no in ([grown[0]] if children else grown):
        kind = "Family" if children else d.choice(["All Clubs", "All Clubs", "One Club", "One Club", "One Club", "Off Peak"])
        fate = d.random()
        old_price = PRICES[kind] - 10 if d.random() < .2 else None
        if fate < .12 and (TODAY - since).days > 90:
            agreement(no, kind, club, since, "Cancelled", since + (TODAY - since) * d.uniform(.3, .97), price=old_price)
        elif fate < .17:
            agreement(no, kind, club, since, "On hold", price=old_price, hold=(us(max(since, ago(d.randrange(5, 40)))), us(TODAY + dt.timedelta(days=d.randrange(10, 70)))))
        elif fate < .19:
            agreement(no, kind, club, since, "Winter pause", price=old_price)
        else:
            agreement(no, kind, club, since, price=old_price)
            if d.random() < .07:
                balances.append([no, club, d.choice(["129.00", "79.00", "-45.50", "189.00", "14.25"]), us(TODAY)])
    if children and d.random() < .3:
        agreement(young[0], "Junior Swim Team", club, since, payer=grown[0])
    if d.random() < .16:
        notes.append([grown[0], d.choice(NOTES), "Front desk", us(ago(d.randrange(1, 300)))])

# What every real export has: a few rows nobody has looked at in years.
next(m for m in members[200:] if m[13] == "Child")[3] = "31/14/2015"
next(m for m in members[300:] if m[4])[4] = "hana.example.com"
agreement(99_213, "One Club", home, ago(800))

HEAD_MEMBERS = ["Member No", "Surname", "First Name", "DOB", "E-mail", "Cell", "Street", "Town", "Zip", "Home Club", "Member Since", "Key Tag", "Family No", "Relation", "Parent No", "Locker"]
HEAD_AGREEMENTS = ["Agreement No", "Member No", "Agreement Type", "Club", "Status", "Begin Date", "Expiry", "Dues", "Billing Cycle", "Payer No", "Hold Start", "Hold End"]


def sheet(path, title, head, rows):
    """The smallest Excel file that is one, with a title above the headings as reports have."""
    def cell(c, r, v):
        ref = f"{chr(65 + c)}{r}"
        return f'<c r="{ref}"><v>{v}</v></c>' if isinstance(v, int) else f'<c r="{ref}" t="inlineStr"><is><t>{escape(str(v))}</t></is></c>' if v != "" else ""
    lines = [[title], [], head, *rows]
    body = "".join(f'<row r="{r}">{"".join(cell(c, r, v) for c, v in enumerate(row))}</row>' for r, row in enumerate(lines, 1))
    ns = 'xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"'
    rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
    pkg = "http://schemas.openxmlformats.org/package/2006"
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", f'<Types xmlns="{pkg}/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>')
        z.writestr("_rels/.rels", f'<Relationships xmlns="{pkg}/relationships"><Relationship Id="r1" Type="{rel}/officeDocument" Target="xl/workbook.xml"/></Relationships>')
        z.writestr("xl/workbook.xml", f'<workbook {ns} xmlns:r="{rel}"><sheets><sheet name="Members" sheetId="1" r:id="r1"/></sheets></workbook>')
        z.writestr("xl/_rels/workbook.xml.rels", f'<Relationships xmlns="{pkg}/relationships"><Relationship Id="r1" Type="{rel}/worksheet" Target="worksheets/sheet1.xml"/></Relationships>')
        z.writestr("xl/worksheets/sheet1.xml", f"<worksheet {ns}><sheetData>{body}</sheetData></worksheet>")


out = pathlib.Path(sys.argv[1])
out.mkdir(parents=True)
table = lambda name, head, rows, by: (out / name).write_text("\r\n".join(by.join(str(v) for v in row) for row in [head, *rows]) + "\r\n", encoding="cp1252")
sheet(out / "Members.xlsx", "Tidewater member list", HEAD_MEMBERS, members)
table("Agreements.csv", HEAD_AGREEMENTS, agreements, ";")
table("Balances due.csv", ["Member No", "Club", "Balance", "As Of"], balances, ",")
table("Staff notes.csv", ["Member No", "Note", "Entered By", "Date"], notes, "\t")

# Added at the desk later, in Harbor's own format: the payment provider's references, and who else may collect Junia.
later = pathlib.Path(sys.argv[1] + "-later")
later.mkdir()
(later / "harbor.json").write_text('{ "format": "harbor-import", "version": 1, "source": "old-system" }')
payers = {a[9] or a[1]: a[3] for a in agreements if a[1] != 99_213}
stored = [[f"T-{no}", no, club.lower().replace(" ", "-"), "demo", f"tok_{no}", "card", f"Visa ending {1000 + no % 9000}", TODAY.replace(year=TODAY.year + 2, day=1), "true"] for no, club in payers.items() if d.random() < .98]
(later / "payment_methods.csv").write_text("id,payer_person_id,club_id,provider,token_ref,kind,label,expires_on,is_default\n" + "".join(",".join(map(str, row)) + "\n" for row in stored))
(later / "relationships.csv").write_text(f"id,from_person_id,to_person_id,kind,rights,starts_on,ends_on\nR-1,{emeka},{junia},caregiver,,,\n")
print(len(members), "members,", len(agreements), "agreements,", len(balances), "balances,", len(notes), "notes")
