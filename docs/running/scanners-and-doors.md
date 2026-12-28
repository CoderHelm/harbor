---
menu: Scanners and doors
description: Connect a scanner or a door that opens by itself, and keep letting people in while the internet is down.
order: 40
who: Somebody who can manage doors and entry, and can install a program on the machine at the door
needs: Rust, to build the program
also: harbor-desk desk service door relay turnstile gate offline barcode reader serial machine pair hardware
---

# Connect scanners and doors

A browser at the front desk needs nothing more than a scanner that types, which most do. Install the desk service, `harbor-desk`, for a door that opens by itself, or for a desk that lets people in while the internet is down.

It is one small program for Windows, macOS and Linux. Build it from the repository:

```sh
cargo build --release -p harbor-desk
```

## Pair a machine

1. Open **Settings**, **Access and doors**, **Desks and doors** and add the door or the desk.
2. Open **Machines** and press **Add a machine**. Harbor shows a code that works once, for 15 minutes.
3. On the machine, run this with your Harbor address and that code:

   ```sh
   harbor-desk pair https://harbor.example.com ABCD-EFGH
   ```

The machine now has its own key, for one club. It cannot read members or money. The key is in the folder `harbor-desk-data`, or in the one you name with `--data`. Keep that folder private.

## Run it

```sh
harbor-desk run --scanner serial:/dev/ttyACM0 --door simulated
```

| Option | Choices |
| --- | --- |
| `--scanner` | `keyboard` reads what a scanner types into the window. `serial:` and a port reads a serial scanner. Give it more than once for several |
| `--door` | `none`, or `simulated`, which prints when it would open. A relay needs an adapter written for it in `crates/harbor-desk` |

Start it with your system's own service manager, so that it comes back after a power cut.

## When the internet is down

The service keeps a signed list of who may come in, renewed every few minutes. While the link is down it decides from that list, writes each entry to disk before the door opens, and sends them in order when the link is back. Harbor files each one once, however often it is sent.

The list runs out after 24 hours, or what the club set under **Access and doors**, **Rules**. After that the door stays shut and staff let people in at the desk. A freeze or an ended membership reaches the door only once the link is back.

## A screen at the entrance

A computer or tablet that shows whether somebody may come in needs no program. [Pair it in its browser](../desk/scan-mode.md#without-anybody-signed-in).

## If a machine is lost

Open it under **Access and doors**, **Machines** and press **Switch off**. Its key stops working at once. A lost machine keeps the list it had until that runs out. The list holds no contact details and no secrets that make a code.
