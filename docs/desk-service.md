# Scanners and doors

A web browser at the front desk needs nothing more than a scanner that types, which most do. Install the desk service, `harbor-desk`, when you want a door that opens by itself, or a desk that keeps letting people in while the internet is down.

It is one small program for Windows, macOS and Linux. There is no release yet, so build it with `cargo build --release -p harbor-desk`.

## Pair it

1. In Harbor, open **Access**, then **Machines**, and add the machine. Harbor shows a code that works once, for 15 minutes.
2. On the machine, run it once with your Harbor address and that code:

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
| `--door` | `none`, or `simulated`, which prints when it would open. A real relay needs an adapter, and none is written yet |

Start it with your system's own service manager so that it comes back after a power cut.

## When the link is down

The service keeps a signed list of who may come in, renewed every few minutes. While the link is down it decides from that list, writes each entry to disk before the door opens, and sends them in order when the link is back. Harbor files each one once, however often it is sent.

The list runs out after 24 hours, or what the club set. After that the door stays shut and staff let people in at the desk. A freeze or an ended membership reaches the door only once the link is back.

## If a machine is lost

Open it under **Access**, **Machines**, and switch it off. Its key stops working at once. A lost machine keeps the list it had until that runs out, but the list holds no contact details and no secrets that make a code.
