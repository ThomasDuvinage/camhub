//! Adds and removes rules in the config file as text, so comments and layout
//! elsewhere in the file survive.

use anyhow::{Context, Result, bail};
use camhub_supervisor::config::Config;

/// Where the `cameras:` list and its items are, as line indexes.
struct Layout {
    lines: Vec<String>,
    /// The `cameras:` line.
    key: usize,
    /// Indentation of the list's `- ` markers.
    indent: usize,
    /// First line and end (exclusive) of each item.
    items: Vec<(usize, usize)>,
}

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

fn is_blank_or_comment(line: &str) -> bool {
    let t = line.trim();
    t.is_empty() || t.starts_with('#')
}

fn layout(text: &str) -> Result<Layout> {
    let mut lines: Vec<String> = text.split_inclusive('\n').map(str::to_owned).collect();
    if let Some(last) = lines.last_mut()
        && !last.ends_with('\n')
    {
        last.push('\n');
    }
    let key = lines
        .iter()
        .position(|l| l.starts_with("cameras:"))
        .context("no top-level `cameras:` key")?;
    let value = lines[key]["cameras:".len()..].split('#').next().unwrap_or("").trim().to_owned();
    match value.as_str() {
        "" => {}
        "[]" => lines[key] = "cameras:\n".into(),
        _ => bail!("cannot edit `cameras:` written on one line; use one `- name:` block per camera"),
    }

    let indent = lines[key + 1..]
        .iter()
        .find(|l| !is_blank_or_comment(l))
        .filter(|l| l.trim_start().starts_with('-'))
        .map_or(2, |l| indent_of(l));
    let mut starts = Vec::new();
    let mut end = lines.len();
    for (i, line) in lines.iter().enumerate().skip(key + 1) {
        if is_blank_or_comment(line) {
            continue;
        }
        let item = indent_of(line) == indent && line.trim_start().starts_with('-');
        if item {
            starts.push(i);
        } else if indent_of(line) <= indent {
            end = i;
            break;
        }
    }

    let items = starts
        .iter()
        .enumerate()
        .map(|(n, &start)| {
            let mut stop = starts.get(n + 1).copied().unwrap_or(end);
            // Trailing blank lines and outer comments belong to what follows.
            while stop > start + 1
                && is_blank_or_comment(&lines[stop - 1])
                && (lines[stop - 1].trim().is_empty() || indent_of(&lines[stop - 1]) <= indent)
            {
                stop -= 1;
            }
            (start, stop)
        })
        .collect();
    Ok(Layout { lines, key, indent, items })
}

fn names(text: &str) -> Result<Vec<String>> {
    let cfg: Config = serde_yaml_ng::from_str(text).context("invalid config")?;
    Ok(cfg.cameras.into_iter().map(|c| c.name).collect())
}

fn item_name(l: &Layout, (start, end): (usize, usize)) -> Result<String> {
    let block: String = l.lines[start..end]
        .iter()
        .map(|line| line.get(l.indent..).unwrap_or("\n"))
        .collect();
    let value: Vec<serde_yaml_ng::Value> =
        serde_yaml_ng::from_str(&block).context("cannot edit this config layout")?;
    value
        .first()
        .and_then(|v| v.get("name"))
        .and_then(|v| v.as_str())
        .map(str::to_owned)
        .context("a camera rule has no name")
}

/// Insert `rules` (a YAML list without indentation). Rules are matched in
/// order, so they go first, or last when they would match any device.
pub fn add(text: &str, rules: &str, last: bool) -> Result<String> {
    let before = if text.trim().is_empty() { Vec::new() } else { names(&normalized(text)?)? };
    let mut l = layout(if text.trim().is_empty() { "cameras:\n" } else { text })?;
    let block: Vec<String> = rules
        .lines()
        .map(|line| format!("{}{line}\n", " ".repeat(l.indent)))
        .collect();
    let added = names(&format!("cameras:\n{}", block.concat()))?;

    let (at, block) = match l.items.last() {
        Some(&(_, end)) if last => (end, [vec!["\n".to_owned()], block].concat()),
        Some(_) => (l.key + 1, [block, vec!["\n".to_owned()]].concat()),
        None => (l.key + 1, block),
    };
    l.lines.splice(at..at, block);
    let out = l.lines.concat();

    let expected = if last { [before, added].concat() } else { [added, before].concat() };
    if names(&out)? != expected {
        bail!("cannot edit this config layout; add the rule by hand:\n{rules}");
    }
    Ok(out)
}

/// Delete every rule called `name`.
pub fn remove(text: &str, name: &str) -> Result<String> {
    let before = names(&normalized(text)?)?;
    if !before.iter().any(|n| n == name) {
        bail!("no camera called '{name}' in the config");
    }
    let mut l = layout(text)?;
    let mut doomed = Vec::new();
    for &item in &l.items {
        if item_name(&l, item)? == name {
            doomed.push(item);
        }
    }
    for &(start, mut end) in doomed.iter().rev() {
        if l.lines.get(end).is_some_and(|line| line.trim().is_empty()) {
            end += 1;
        }
        l.lines.drain(start..end);
    }
    let expected: Vec<String> = before.into_iter().filter(|n| n != name).collect();
    if expected.is_empty() {
        l.lines[l.key] = "cameras: []\n".into();
    }
    let out = l.lines.concat();
    if names(&out)? != expected {
        bail!("cannot edit this config layout; remove '{name}' by hand");
    }
    Ok(out)
}

/// `cameras:` with no items parses as null; treat it as an empty list.
fn normalized(text: &str) -> Result<String> {
    let mut l = layout(text)?;
    if l.items.is_empty() {
        l.lines[l.key] = "cameras: []\n".into();
    }
    Ok(l.lines.concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONFIG: &str = "# header\ncameras:\n  # about one\n  - name: one\n    match: { vendor_id: \"1\" }\n    docker:\n      image: a # keep\n\n  - name: two\n    match: {}\n    docker: { image: b }\n";
    const RULE: &str = "- name: new\n  match: {}\n  docker:\n    image: c\n";

    #[test]
    fn add_first_and_last_keeps_the_rest() {
        let first = add(CONFIG, RULE, false).unwrap();
        assert_eq!(names(&first).unwrap(), ["new", "one", "two"]);
        assert!(first.contains("# header") && first.contains("image: a # keep"));
        assert_eq!(names(&add(CONFIG, RULE, true).unwrap()).unwrap(), ["one", "two", "new"]);
    }

    #[test]
    fn add_then_remove_is_unchanged() {
        for last in [false, true] {
            let added = add(CONFIG, RULE, last).unwrap();
            assert_eq!(remove(&added, "new").unwrap().trim_end(), CONFIG.trim_end());
        }
    }

    #[test]
    fn empty_configs() {
        for empty in ["", "cameras:\n", "cameras: []\n"] {
            assert_eq!(names(&add(empty, RULE, false).unwrap()).unwrap(), ["new"]);
        }
        let out = remove(&add("", RULE, false).unwrap(), "new").unwrap();
        assert_eq!(out, "cameras: []\n");
    }

    #[test]
    fn unindented_list_and_following_key() {
        let text = "cameras:\n- name: one\n  match: {}\n  docker: { image: a }\nother: 1\n";
        let out = add(text, RULE, true).unwrap();
        assert!(out.ends_with("other: 1\n"));
        assert_eq!(names(&out).unwrap(), ["one", "new"]);
    }

    #[test]
    fn refuses_what_it_cannot_edit() {
        assert!(remove(CONFIG, "missing").is_err());
        assert!(add("cameras: [{name: a, match: {}, docker: {image: a}}]\n", RULE, false).is_err());
    }
}
