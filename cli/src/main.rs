mod edit;
mod registry;

use anyhow::{Context, Result, bail};
use camhub_supervisor::config::{Action, CameraEntry, Config};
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
    if let Some(other) = same_devices(&text, &rules)? {
        bail!("'{other}' already handles these cameras; `camhub remove {other}` first");
    }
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

/// The rule in `config` that matches exactly the devices one of `rules` does.
/// Rules narrowed to a serial, port or udev name don't count.
fn same_devices(config: &str, rules: &str) -> Result<Option<String>> {
    if config.trim().is_empty() {
        return Ok(None);
    }
    let parse = |text: &str| serde_yaml_ng::from_str::<Option<Vec<CameraEntry>>>(text);
    let value: serde_yaml_ng::Value = serde_yaml_ng::from_str(config)?;
    let existing: Vec<CameraEntry> = match value.get("cameras") {
        Some(list) if !list.is_null() => serde_yaml_ng::from_value(list.clone())?,
        _ => return Ok(None),
    };
    let new = parse(rules)?.unwrap_or_default();
    Ok(existing
        .into_iter()
        .find(|old| {
            let a = &old.matcher;
            a.serial.is_none()
                && a.usb_port.is_none()
                && a.udev_name.is_none()
                && new.iter().any(|n| {
                    let b = &n.matcher;
                    a.connection_type == b.connection_type
                        && a.vendor_id.eq_ignore_ascii_case(&b.vendor_id)
                        && a.product_id.eq_ignore_ascii_case(&b.product_id)
                })
        })
        .map(|old| old.name))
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

#[cfg(test)]
mod tests {
    use super::*;

    const RULE: &str = "- name: new\n  match: { connection_type: usb, vendor_id: \"8086\", product_id: 0AD3 }\n  docker: { image: a }\n";

    fn config(matcher: &str) -> String {
        format!("cameras:\n  - name: old\n    match: {matcher}\n    docker: {{ image: a }}\n")
    }

    #[test]
    fn finds_a_rule_for_the_same_devices() {
        let same = config("{ connection_type: usb, vendor_id: \"8086\", product_id: 0ad3 }");
        assert_eq!(same_devices(&same, RULE).unwrap().as_deref(), Some("old"));
        let narrower = config("{ connection_type: usb, vendor_id: \"8086\", product_id: 0ad3, serial: \"1\" }");
        assert_eq!(same_devices(&narrower, RULE).unwrap(), None);
        assert_eq!(same_devices(&config("{ connection_type: v4l2 }"), RULE).unwrap(), None);
        assert_eq!(same_devices("cameras: []\n", RULE).unwrap(), None);
    }
}
