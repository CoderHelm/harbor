use std::path::PathBuf;

use anyhow::Context;
use clap::{Parser, Subcommand};
use harbor_desk::desk::Desk;
use harbor_desk::store::{Identity, Store};
use harbor_desk::{drivers, link};

#[derive(Parser)]
#[command(name = "harbor-desk", version, about = "Connects scanners and doors to Harbor, and keeps them working when the link is down.")]
struct Cli {
    /// Where this machine keeps its key and what it has not sent yet.
    #[arg(long, env = "HARBOR_DESK_DATA", default_value = "harbor-desk-data", global = true)]
    data: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Pair this machine with a code from Harbor. Do it once.
    Pair {
        /// Harbor's address, such as https://harbor.example.com
        server: String,
        /// The code Harbor shows when you add the machine.
        code: String,
    },
    /// Read scans and open the door.
    Run {
        /// keyboard, or serial:/dev/ttyACM0
        #[arg(long, default_value = "keyboard")]
        scanner: Vec<String>,
        /// simulated or none
        #[arg(long, default_value = "none")]
        door: String,
    },
    /// Say who this machine is and what it still has to send.
    Status,
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Pair { server, code } => {
            let server = server.trim_end_matches('/').to_string();
            let local = ["http://127.0.0.1", "http://localhost"].iter().any(|l| server.starts_with(l));
            anyhow::ensure!(server.starts_with("https://") || local, "Use an address that starts with https://");
            let paired = link::pair(&server, &code)?;
            Store::save_identity(&cli.data, &Identity { server, paired: paired.clone() })?;
            println!("This is now {} at {}. Start it with: harbor-desk run", paired.name, paired.club);
        }
        Command::Status => {
            let who = identity(&cli.data)?;
            println!("{} at {}, connected to {}", who.paired.name, who.paired.club, who.server);
            println!("Entries still to send: {}", Store::open(&cli.data, &who)?.waiting());
        }
        Command::Run { scanner, door } => {
            let desk = Desk::open(&cli.data, identity(&cli.data)?, drivers::door(&door)?)?;
            for s in &scanner {
                let (scanner, desk) = (drivers::scanner(s)?, desk.clone());
                std::thread::spawn(move || {
                    if let Err(e) = desk.read_from(scanner) {
                        eprintln!("{e:#}");
                    }
                });
            }
            desk.keep_up()?;
        }
    }
    Ok(())
}

fn identity(data: &std::path::Path) -> anyhow::Result<Identity> {
    Store::identity(data)?.context("This machine is not paired yet. Add it in Harbor under Access, then run: harbor-desk pair <address> <code>")
}
