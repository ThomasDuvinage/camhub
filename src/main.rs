mod config;
mod device;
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

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::List => {
            for d in monitor::enumerate()? {
                println!(
                    "{:<5} vendor={:<5} product={:<5} serial={:<16} {}",
                    d.connection_type, d.vendor_id, d.product_id, d.serial,
                    d.devnode.as_deref().unwrap_or("-")
                );
            }
            Ok(())
        }
        Command::Run { config, dry_run } => run(config, dry_run),
    }
}

fn run(config_path: PathBuf, dry_run: bool) -> Result<()> {
    let cfg = Config::load(&config_path)?;
    let mut runner = Runner::new(dry_run);

    let stop = Arc::new(AtomicBool::new(false));
    {
        let stop = stop.clone();
        ctrlc::set_handler(move || stop.store(true, Ordering::SeqCst))?;
    }

    println!("watching cameras ({} rules), Ctrl-C to quit", cfg.cameras.len());
    let result = monitor::watch(&stop, |ev| match ev {
        Event::Added(dev) => {
            println!("+ {} {}:{} {}", dev.connection_type, dev.vendor_id, dev.product_id, dev.serial);
            if let Some(entry) = cfg.find(&dev) {
                println!("  matched '{}'", entry.name);
                if let Err(e) = runner.start(entry, &dev) {
                    eprintln!("  error: {e:#}");
                }
            }
        }
        Event::Removed(dev) => {
            println!("- {} {}:{} {}", dev.connection_type, dev.vendor_id, dev.product_id, dev.serial);
            if let Err(e) = runner.stop(&dev.syspath) {
                eprintln!("  error: {e:#}");
            }
        }
    });

    println!("shutting down");
    runner.stop_all();
    result
}
