mod edit;
mod registry;

use anyhow::{Context, Result, bail};
use camhub_supervisor::config::{Action, Config};
use clap::{Parser, Subcommand};
use std::{
    io::{IsTerminal, Write},
    path::{Path, PathBuf},
};

#[derive(Parser)]
#[command(name = "camhub", about = "Add and remove cameras in the supervisor's config")]
struct Cli {
    /// The supervisor's config file
    #[arg(short, long, global = true, default_value = "config/cameras.yaml")]
    config: PathBuf,
    /// Registry index, URL or file
    #[arg(long, global = true, env = "CAMHUB_REGISTRY", default_value = registry::DEFAULT_URL)]
    registry: String,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List the cameras in your config
    List {
        /// List the registry's cameras instead
        #[arg(short, long)]
        available: bool,
    },
    /// Add a camera from the registry to your config
    Add {
        name: String,
        /// Don't ask for confirmation
        #[arg(short, long)]
        yes: bool,
    },
    /// Remove a camera from your config
    Remove { name: String },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::List { available: false } => list(&cli.config),
        Command::List { available: true } => {
            let cameras = registry::load(&cli.registry)?;
            if cameras.is_empty() {
                println!("The registry has no cameras yet.");
            }
            for c in cameras {
                println!("{:<24} {:<8} {}", clean(&c.name), clean(&c.tag), clean(&c.description));
            }
            Ok(())
        }
        Command::Add { name, yes } => add(&cli.config, &cli.registry, &name, yes),
        Command::Remove { name } => {
            write(&cli.config, &edit::remove(&read(&cli.config)?, &name)?)?;
            println!("Removed '{name}'. Restart the supervisor to apply it.");
            Ok(())
        }
    }
}

/// Registry text is other people's: keep terminal escape codes out of it.
fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect()
}

fn list(path: &Path) -> Result<()> {
    let cfg = Config::load(path)?;
    if cfg.cameras.is_empty() {
        println!("No cameras in {}.", path.display());
    }
    for cam in cfg.cameras {
        let m = &cam.matcher;
        let runs = match &cam.action {
            Action::Docker(d) => d.image.clone(),
            Action::Compose(c) => format!("compose {}", c.file.display()),
        };
        println!(
            "{:<24} {:<5} {}:{}  {runs}",
            cam.name,
            m.connection_type.as_deref().unwrap_or("any"),
            m.vendor_id,
            m.product_id
        );
    }
    Ok(())
}

fn add(config: &Path, source: &str, name: &str, yes: bool) -> Result<()> {
    let cameras = registry::load(source)?;
    let camera = cameras
        .iter()
        .find(|c| c.name == name)
        .with_context(|| format!("no camera called '{name}' in the registry (see `camhub list --available`)"))?;
    let text = if config.exists() { read(config)? } else { String::new() };
    if !text.trim().is_empty() && Config::load(config)?.cameras.iter().any(|c| c.name == name) {
        bail!("'{name}' is already in {}; `camhub remove {name}` first", config.display());
    }
    let rules = camera.rules()?;
    let out = edit::add(&text, &rules, camera.matches_anything())?;

    println!("{} by {}", clean(name), clean(&camera.author));
    println!("{}/tree/{}\n\n{rules}", clean(&camera.repository), clean(&camera.tag));
    let permissions = camera.permissions();
    if !permissions.is_empty() {
        println!("The container gets:");
        for p in permissions {
            println!("  - {p}");
        }
    }
    if !yes && !confirm(&format!("Add it to {}?", config.display()))? {
        bail!("nothing changed");
    }
    write(config, &out)?;
    println!("Added '{name}'. Restart the supervisor to apply it.");
    Ok(())
}

fn confirm(question: &str) -> Result<bool> {
    if !std::io::stdin().is_terminal() {
        bail!("not a terminal: pass --yes to confirm");
    }
    print!("{question} [y/N] ");
    std::io::stdout().flush()?;
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    Ok(matches!(answer.trim(), "y" | "Y" | "yes"))
}

fn read(path: &Path) -> Result<String> {
    std::fs::read_to_string(path).with_context(|| format!("cannot read config {}", path.display()))
}

/// Written in place, so the file keeps its owner and any symlink.
fn write(path: &Path, text: &str) -> Result<()> {
    std::fs::write(path, text).with_context(|| format!("cannot write config {}", path.display()))
}
