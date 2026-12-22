# 14. Connectors

Somebody at a club picks the app they use today from a list, signs in or pastes its key, and sees what was found. Harbor brings it over, first as a trial, then again and again until the club switches. This page says how, and how to write a connector.

A connector for a database is a [recipe](../recipe.md). This page is about apps that answer over the web, and about the files an app exports.

**No connector has been tried against a real account yet.** The list says so beside each one, and it stays there until somebody has done it.

## What a connector does

It reads, and turns what the app gives into the [import format](../import-format-v1.md). That is all. What it brings is a delivery like any other: every row is checked, a trial writes nothing, the money has to agree, and the switch is the same. A connector never writes a member or an amount into Harbor and cannot go round a check.

Some connectors have a second half that passes on what people do in Harbor to the app they still use. It has its own page. In the list, a connector with both halves says **Works together with Harbor**. One that only reads says **Brings your data over**.

## What an app cannot give

A missed or a double charge is the worst thing a move can cause, so nothing that is missing is filled in.

- **A file comes whole or not at all.** If an app does not say what a member pays, its connector brings no memberships. The list says "Does not give: memberships, because the price is not in what the app answers", and the move asks for that file.
- **The last day billed has to be known.** Harbor bills from the day after it. When the app does not say it for a membership that is billed again and again, that membership is refused with a reason, and the others go on. The connector writes down that it was not given, never a date it guessed. When the app says the day of its next bill, the last day billed is the day before, because that is the day Harbor would bill.
- **Who pays is asked, not assumed.** If an app only says who holds a membership, the connector does not call them the payer.
- **Words are matched one by one.** A state or a billing period the connector does not know stops the read and names the word.
- **Money is exact.** An amount that is not an exact decimal stops the read.
- **What a person knows, a person says.** An app may not give the currency or the country of a club. The connect page asks for it, and shows it as an answer of the club.
- **Bank account numbers are never kept.** When a file holds a column of them, the import stops before anything is stored from it, throws the files away and names the column.
- **Cards never come from an app.** Moving them is between the club and its payment provider, who gives a file of references.

## Reading

An app is read in pages. After each page the connector says where to go on, so a long read can stop and continue later.

- **Changes while it reads.** Lists move while they are read. When the app says how many there are, that number has to be the same at the start and the end, and equal to the rows that came. Otherwise the read starts again, and after three times nothing is taken. An answer that does not say whether there is more stops the read, because a list cut short looks like people who left.
- **The same row twice** is taken once when it is equal. When it differs, the read starts again.
- **Only what changed**, when the app can say it. A read of everything still runs every day, because only that shows who is gone.
- **Limits.** Harbor stays under the limit the app writes about. When the app says "too many", Harbor waits as long as it is told, and gives up for now after a few times.
- **How old it is.** If the app does not say, the time is when the read began, and Harbor says that the data may be older.

## Keys

A key is handled like the password of a [database](05-moving-your-data.md).

- Adding or changing one needs somebody who may run imports and who has just signed in again.
- The browser sends it once. Harbor seals it for the function outside the network, which alone can open it. It is never shown again, and it is in no log, error, activity or answer. What an app says back is searched for it first.
- It belongs to one address. Each connector makes the address from the club's settings and only from its own list, always with TLS. An address inside a private network is refused, and a redirect is not followed.
- Only the paths a connector lists can be called. Harbor asks only for the fields it needs, and never for passwords or their fingerprints, one-time codes or bank account numbers.
- A key that can only read is enough, and the page asks for one.

## Acting, and what every connector has to live with

**No app we have read about says that it recognises a repeated request.** So nothing that costs money, books a place or freezes a membership may be sent a second time because the first answer was lost. It is looked up there first. Where it cannot be looked up, a person decides.

## An app without a usable API

Its connector is its export files. It has a guide to which reports to download, and the headings they are known by. Files are then matched the usual way, with the first answers filled in. Headings that do not fit are treated as any other file: Harbor asks.

## The list

Search, a plain name, what it brings and how, and what it does not give. There are no logos. "My app is not here" leads to files and to a database.

A name says what a connector reads from and nothing else. There is no comparison and nothing that sounds as if that company approved it. Before a connector is offered, somebody reads the terms of the app about using its API for this, because some apps forbid it.

Its state is one of these:

| State | Means |
| --- | --- |
| Tried with test data only | It passes the shared tests, with invented answers |
| Tried with a real account | Somebody brought a real club over with it. The month is shown |

## Writing one

The interface is in `harbor_core::connectors` and needs nothing from the server. A connector can live in a repository of its own and be handed to Harbor at its start, with `harbor_core::connectors::add` or as files in the folder `HARBOR_CONNECTORS`.

```rust
pub trait Connector: Send + Sync {
    /// What it is called, what it reads, what it cannot give, how it signs in and how fast it may ask.
    fn about(&self) -> &About;
    /// The only host it calls, made from the club's settings.
    fn host(&self, settings: &Settings) -> Result<String, Stop>;
    /// The next page, from the start when `from` is empty.
    fn page<'a>(&'a self, wire: &'a mut dyn Wire, settings: &'a Settings, since: Option<DateTime<Utc>>, from: Option<&'a str>) -> Later<'a, Page>;
    /// One record, fresh.
    fn one<'a>(&'a self, wire: &'a mut dyn Wire, settings: &'a Settings, kind: Kind, id: &'a str) -> Later<'a, One>;
}
```

`Wire` carries a call to the app. It adds the key, keeps to the limits and refuses every path that is not listed, so a connector never holds the key.

### Without writing Rust

Many apps answer with lists in JSON. For those a connector is one text file that names the host, the way to sign in, how pages follow each other, the lists, and which field goes into which column. It can only read with GET, cannot calculate, and stops at a word it does not know. An app that needs more gets a connector in Rust. [Write a connector](../connectors.md) explains the file.

### The tests every connector passes

Each comes with recorded answers, all invented. `connectors::proof::run` then shows that:

1. Every file it says it gives comes, passes the import's own check, and holds only columns of the format.
2. What it says it cannot give is never there.
3. Stopping after any page and going on gives the same files as reading at once.
4. Reading twice gives the same files.
5. A wrong key, an answer of "too many" and a broken page each stop it, and so does everything its recorded answers list as wrong, such as an unknown word. Nothing is taken.
6. It calls only its own host and only the paths it lists.
7. The key is in no text it leaves behind, even when the app repeats it.
