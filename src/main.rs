mod config;
mod device;
mod docker;
mod monitor;
mod runner;

use anyhow::Result;
use clap::{Parser, Subcommand};
use std::{
    path::PathBuf,
    sync::{atomic::{AtomicBool, Ordering}, Arc},
};

use config::Config;
use monitor::Event;
use runner::Runner;

#[derive(Parser)]
#[command(about = "Start/stop Docker containers when cameras are plugged/unplugged")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Watch for cameras and run the configured containers
    Run {
        #[arg(short, long, default_value = "config/cameras.yaml")]
        config: PathBuf,
        /// Print docker commands instead of executing them
        #[arg(long)]
        dry_run: bool,
    },
    /// List connected cameras (handy to fill in the config)
    List,
}

#[tokio::main]
async fn main() -> Result<()> {
    match Cli::parse().command {
        Command::List => {
            for d in monitor::enumerate()? {
                println!(
                    "{:<5} vendor={:<5} product={:<5} serial={:<16} {}",
                    d.connection_type, d.vendor_id, d.product_id, d.serial,
                    d.devnode.as_deref().unwrap_or("-")
                );
                println!("      physical={}", d.physical);
            }
            Ok(())
        }
        Command::Run { config, dry_run } => run(config, dry_run).await,
    }
}

async fn run(config_path: PathBuf, dry_run: bool) -> Result<()> {
    let cfg = Config::load(&config_path)?;
    let mut runner = Runner::new(dry_run)?;

    // udev is polled on a dedicated thread and feeds events into a channel.
    let stop = Arc::new(AtomicBool::new(false));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let watcher = {
        let stop = stop.clone();
        std::thread::spawn(move || monitor::watch(&stop, tx))
    };

    println!("watching cameras ({} rules), Ctrl-C to quit", cfg.cameras.len());
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => break,
            ev = rx.recv() => match ev {
                Some(ev) => handle(&cfg, &mut runner, ev).await,
                None => break, // watcher thread ended (error)
            },
        }
    }

    println!("shutting down");
    stop.store(true, Ordering::SeqCst);
    runner.stop_all().await;
    watcher.join().expect("watcher thread panicked")
}

async fn handle(cfg: &Config, runner: &mut Runner, ev: Event) {
    match ev {
        Event::Added(dev) => {
            println!("+ {} {}:{} {}", dev.connection_type, dev.vendor_id, dev.product_id, dev.serial);
            if let Some(entry) = cfg.find(&dev) {
                println!("  matched '{}'", entry.name);
                if let Err(e) = runner.start(entry, &dev).await {
                    eprintln!("  error: {e:#}");
                }
            }
        }
        Event::Removed(dev) => {
            println!("- {} {}:{} {}", dev.connection_type, dev.vendor_id, dev.product_id, dev.serial);
            if let Err(e) = runner.stop(&dev.syspath).await {
                eprintln!("  error: {e:#}");
            }
        }
    }
}
