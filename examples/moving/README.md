# Exports to try a move with

Everything a club called Tidewater would get out of an imagined old system. The people are invented, the addresses end in example.com and the phone numbers do not exist. [The guide](../../docs/moving/README.md) uses these files in its pictures.

The dates are written for 12 March 2030. To get the same files dated today, press **Try it with invented files** under **Move data**, or run `harbor import example <new folder>`.

| Folder | What is in it |
| --- | --- |
| `exports` | What you would send to Harbor, with that system's own headings. The six files with small letters are the class schedule in Harbor's own format, which goes in the same folder |
| `billed` | What the old system billed at Tidewater North in two months, to prove billing with |
| `mapping.json` | The answers to Harbor's questions, for whoever wants to skip them. Put it in `exports` |

## What to find

The files have the kinds of mistakes real ones have. Try to find them with the guide before you read on.

- **Nobody says what a balance means.** Harbor asks whether 89.00 is owed or in credit. Here it is owed, and brackets mean credit.
- **Two words Harbor does not know.** `Winding Down` is an active membership with an end date. `Prospect` is somebody who asked for a price, and stays behind.
- **A birth date that is none.** Abe Nolan was born on 13/32/1986. He is refused, and his agreement with him. Correct it to 11/12/1986 in `Member List.csv` and send the files again.
- **An agreement for nobody.** Member 1999 is not on the list. It was a test account. Give the refused row that reason.
- **Billing that differs, for three causes.** Students pay 45.00 there and 49.00 in the agreements. Eli Reed is on hold and still billed 15.00. In the second month Ivo Novak's bill includes 89.00 he already owed.
- **People worth looking at.** Kim Adler pays for her son and is not a member. Uma and Vic Grant share an email address. Mia Costa left and came back.
