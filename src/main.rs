mod config;
mod dashboard;
mod device;
mod docker;
mod logging;
mod monitor;
mod naming;
mod runner;

use anyhow::Result;
use clap::{Parser, Subcommand};
use std::{
    path::PathBuf,
    sync::{atomic::{AtomicBool, Ordering}, Arc},
};

use config::Config;
use tokio::signal::unix::{signal, SignalKind};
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
        /// Log file (appended). Default: <temp dir>/camhub-supervisor.log
        #[arg(long, env = "CAMHUB_LOG_FILE")]
        log_file: Option<PathBuf>,
        /// Log level: error, warn, info, debug, trace (RUST_LOG overrides)
        #[arg(long, default_value = "info")]
        log_level: String,
        /// Don't remove containers left behind by a previous run that was killed
        #[arg(long)]
        keep_leftovers: bool,
    },
    /// List connected cameras (handy to fill in the config)
    List,
    /// Web page showing the cameras and their containers (read-only)
    Dashboard {
        #[arg(short, long, default_value = "config/cameras.yaml")]
        config: PathBuf,
        /// Port to serve on, on localhost only
        #[arg(short, long, default_value_t = 7878)]
        port: u16,
        /// The supervisor's log file. Default: <temp dir>/camhub-supervisor.log
        #[arg(long, env = "CAMHUB_LOG_FILE")]
        log_file: Option<PathBuf>,
    },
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
                println!("      usb_port={}", d.usb_port);
                if !d.udev_name.is_empty() {
                    println!("      udev_name={}", d.udev_name);
                }
            }
            Ok(())
        }
        Command::Dashboard { config, port, log_file } => {
            let log_file = log_file.unwrap_or_else(logging::default_path);
            dashboard::serve(Config::load(&config)?, port, log_file).await
        }
        Command::Run { config, dry_run, log_file, log_level, keep_leftovers } => {
            let log_file = log_file.unwrap_or_else(logging::default_path);
            let _guard = logging::init(&log_file, &log_level)?;
            tracing::info!("logging to {}", log_file.display());
            run(config, dry_run, keep_leftovers).await
        }
    }
}

async fn run(config_path: PathBuf, dry_run: bool, keep_leftovers: bool) -> Result<()> {
    let cfg = Config::load(&config_path)?;
    let mut runner = Runner::new(dry_run)?;
    if !keep_leftovers {
        // A previous run killed with SIGKILL/crash can't have cleaned up.
        if let Err(e) = runner.cleanup_leftovers().await {
            tracing::error!("cleanup of leftovers failed: {e:#}");
        }
    }

    let mut sigterm = signal(SignalKind::terminate())?;
    let mut sighup = signal(SignalKind::hangup())?; // terminal closed

    // udev is polled on a dedicated thread and feeds events into a channel.
    let stop = Arc::new(AtomicBool::new(false));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let watcher = {
        let stop = stop.clone();
        std::thread::spawn(move || monitor::watch(&stop, tx))
    };

    tracing::info!("watching cameras ({} rules), Ctrl-C to quit", cfg.cameras.len());
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => { tracing::info!("SIGINT received"); break }
            _ = sigterm.recv() => { tracing::info!("SIGTERM received"); break }
            _ = sighup.recv() => { tracing::info!("SIGHUP received"); break }
            ev = rx.recv() => match ev {
                Some(ev) => handle(&cfg, &mut runner, ev).await,
                None => break, // watcher thread ended (error)
            },
        }
    }

    tracing::info!("shutting down");
    stop.store(true, Ordering::SeqCst);
    runner.stop_all().await;
    watcher.join().expect("watcher thread panicked")
}

async fn handle(cfg: &Config, runner: &mut Runner, ev: Event) {
    match ev {
        Event::Added(dev) => {
            tracing::info!("+ {} {}:{} {}", dev.connection_type, dev.vendor_id, dev.product_id, dev.serial);
            if let Some(entry) = cfg.find(&dev) {
                tracing::info!("matched rule '{}'", entry.name);
                if let Err(e) = runner.start(entry, &dev).await {
                    tracing::error!("{e:#}");
                }
            }
        }
        Event::Removed(dev) => {
            tracing::info!("- {} {}:{} {}", dev.connection_type, dev.vendor_id, dev.product_id, dev.serial);
            if let Err(e) = runner.stop(&dev.syspath).await {
                tracing::error!("{e:#}");
            }
        }
    }
}
