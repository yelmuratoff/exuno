//! `memory adopt`: copies the notes a tool keeps of this project into the
//! project's own store, with their index lines, when the store accepts their
//! type. The tool's copies stay as they are; exuno writes only inside the
//! project.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

use super::content;
use super::store::{self, Note, Spec, Store};
use super::{Found, count, put, shown};
use crate::Error;
use crate::config::memory::Settings;
use crate::engine::staging;
use crate::output::style::Style;
use crate::project::Project;

/// What adopting one note of a tool's store does.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Action {
    /// Copy it into the store and list it there.
    Copy { index_line: String },
    /// The store already holds it: list it there when the index does not.
    Held { index_line: String },
    /// The store holds a different file of that name: leave both.
    Conflict,
    /// `line` looks like a credential, which the committed store must not hold.
    Withheld { line: usize },
    /// A type the store does not accept, or none: it stays with the tool.
    Personal { kind: String },
}

pub(super) struct Step<'a> {
    pub spec: &'a Spec,
    pub store: &'a Store,
    pub note: &'a Note,
    pub action: Action,
}

/// What adopting every tool store `found` read for this project does, store
/// by store: a note an earlier store copies counts as held for later ones.
pub(super) fn plan<'a>(found: &'a Found, settings: &Settings) -> Vec<Step<'a>> {
    let mut held: BTreeMap<&str, &str> = BTreeMap::new();
    for (spec, _, notes) in &found.stores {
        if found.specs[*spec].project_store {
            for note in notes {
                held.insert(&note.rel, &note.text);
            }
        }
    }
    let mut steps = Vec::new();
    for (spec, store, notes) in &found.stores {
        let spec = &found.specs[*spec];
        if spec.project_store || store.project.is_empty() {
            continue;
        }
        let index = std::fs::read_to_string(store.dir.join(&spec.index)).unwrap_or_default();
        for note in notes {
            let credential = content::credential_lines(&note.text).first().copied();
            let action = if !settings.accepts(&note.kind) {
                Action::Personal {
                    kind: note.kind.clone(),
                }
            } else if let Some(line) = credential {
                Action::Withheld { line }
            } else {
                let index_line = index_line(&index, note);
                match held.get(note.rel.as_str()) {
                    Some(text) if *text == note.text => Action::Held { index_line },
                    Some(_) => Action::Conflict,
                    None => {
                        held.insert(&note.rel, &note.text);
                        Action::Copy { index_line }
                    }
                }
            };
            steps.push(Step {
                spec,
                store,
                note,
                action,
            });
        }
    }
    steps
}

/// The tool index's line for `note`, else one built from its frontmatter.
fn index_line(index: &str, note: &Note) -> String {
    if let Some(line) = index
        .lines()
        .find(|line| store::links(line).contains(&note.rel))
    {
        return line.to_string();
    }
    built_line(note)
}

/// An index line for `note` from its frontmatter.
fn built_line(note: &Note) -> String {
    let title = if note.name.is_empty() {
        note.rel.trim_end_matches(".md")
    } else {
        &note.name
    };
    match note.description.as_str() {
        "" => format!("- [{title}]({})", note.rel),
        description => format!("- [{title}]({}) — {description}", note.rel),
    }
}

/// How many notes `plan` would copy, for `doctor`.
pub(super) fn copies(steps: &[Step]) -> usize {
    steps
        .iter()
        .filter(|step| matches!(step.action, Action::Copy { .. }))
        .count()
}

pub(super) struct Request<'a> {
    pub root: &'a Path,
    pub home: Option<&'a str>,
    pub dry_run: bool,
}

pub(super) fn run(
    found: &Found,
    request: &Request,
    style: &Style,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<u8, Error> {
    let project = Project::configured(request.root)?;
    let refuse = |err: &mut dyn Write, message: &str| -> Result<u8, Error> {
        put(
            err,
            format!("{}: {message}\n", style.red("Error")).as_bytes(),
        )?;
        Ok(1)
    };
    let settings = match project.memory() {
        Ok(Some(settings)) => settings,
        Ok(None) => {
            return refuse(
                err,
                "project memory is off; set memory.enabled: true in exuno.yaml",
            );
        }
        Err(Error::Config(message)) => return refuse(err, &message),
        Err(other) => return Err(other),
    };
    let Some(store_spec) = found.specs.iter().find(|spec| spec.project_store) else {
        return refuse(err, &format!("{} is not a usable store", settings.dir));
    };
    let store_dir = request.root.join(&settings.dir);
    let steps = plan(found, &settings);
    put(
        out,
        plan_text(&steps, &settings, request.home, style).as_bytes(),
    )?;
    let indexed = lines_to_add(&steps, &store_dir, store_spec);
    if indexed.is_empty() && copies(&steps) == 0 {
        let held_back = steps
            .iter()
            .any(|step| matches!(step.action, Action::Conflict | Action::Withheld { .. }));
        let text = if held_back {
            "Nothing copied; the notes marked ! need you first."
        } else {
            "No project notes to adopt."
        };
        put(out, format!("{}\n", style.dim(text)).as_bytes())?;
        return Ok(0);
    }
    if !indexed.is_empty() {
        let mut text = format!("  {} gains:\n", store_spec.index);
        for line in &indexed {
            text.push_str(&format!("    {line}\n"));
        }
        put(out, format!("{text}\n").as_bytes())?;
    }
    if request.dry_run {
        put(
            out,
            format!("{}\n", style.dim("Dry-run — nothing written.")).as_bytes(),
        )?;
        return Ok(0);
    }
    let (_editing, _) = match super::super::lock_for_edit(&project, "memory adopt", style, err)? {
        Ok(locked) => locked,
        Err(status) => return Ok(status),
    };
    apply(&steps, &store_dir, store_spec, &indexed)?;
    put(
        out,
        done_text(&steps, &settings, request.home, style).as_bytes(),
    )?;
    Ok(0)
}

/// The index lines adopting adds: one per copied or held note the store's
/// index does not list yet.
fn lines_to_add(steps: &[Step], store_dir: &Path, store_spec: &Spec) -> Vec<String> {
    let current = std::fs::read_to_string(store_dir.join(&store_spec.index)).unwrap_or_default();
    let mut listed = store::links(&current);
    let arriving: Vec<&str> = steps
        .iter()
        .filter(|step| matches!(step.action, Action::Copy { .. } | Action::Held { .. }))
        .map(|step| step.note.rel.as_str())
        .collect();
    let reachable =
        |link: &String| arriving.contains(&link.as_str()) || store_dir.join(link).is_file();
    let mut lines = Vec::new();
    for step in steps {
        let (Action::Copy { index_line } | Action::Held { index_line }) = &step.action else {
            continue;
        };
        if listed.contains(&step.note.rel) {
            continue;
        }
        let line = if store::links(index_line).iter().all(reachable) {
            index_line.clone()
        } else {
            built_line(step.note)
        };
        listed.push(step.note.rel.clone());
        listed.extend(store::links(&line));
        lines.push(line);
    }
    lines
}

fn apply(
    steps: &[Step],
    store_dir: &Path,
    store_spec: &Spec,
    lines: &[String],
) -> Result<(), Error> {
    for step in steps {
        if !matches!(step.action, Action::Copy { .. }) {
            continue;
        }
        let dest = store_dir.join(&step.note.rel);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| Error::io(parent, e))?;
        }
        let bytes = std::fs::read(&step.note.path).map_err(|e| Error::io(&step.note.path, e))?;
        staging::create_beside(&dest, &bytes)?;
    }
    if lines.is_empty() {
        return Ok(());
    }
    let index_path = store_dir.join(&store_spec.index);
    let existing = match std::fs::read_to_string(&index_path) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(Error::io(&index_path, e)),
    };
    let mut index = existing.clone().unwrap_or_default();
    if !index.is_empty() && !index.ends_with('\n') {
        index.push('\n');
    }
    for line in lines {
        index.push_str(line);
        index.push('\n');
    }
    if existing.is_some() {
        staging::write_beside(&index_path, index.as_bytes())
    } else {
        staging::create_beside(&index_path, index.as_bytes())
    }
}

fn plan_text(steps: &[Step], settings: &Settings, home: Option<&str>, style: &Style) -> String {
    let mut text = String::new();
    let mut last: Option<&Path> = None;
    for step in steps {
        if last != Some(step.store.dir.as_path()) {
            text.push_str(&format!(
                "\n  {} {}\n",
                style.bold(&step.spec.tool),
                style.dim(&shown(&step.store.dir, home))
            ));
            last = Some(&step.store.dir);
        }
        let (rel, dir) = (&step.note.rel, &settings.dir);
        let line = match &step.action {
            Action::Copy { .. } => format!("{} {rel} → {dir}/{rel}", style.green("✓")),
            Action::Held { .. } => format!("{} {rel} is already in {dir}/", style.green("✓")),
            Action::Conflict => format!(
                "{} {rel} differs from {dir}/{rel} — both kept; merge them by hand",
                style.yellow("!")
            ),
            Action::Withheld { line } => format!(
                "{} {rel} line {line} looks like a credential — remove it, then adopt again",
                style.yellow("!")
            ),
            Action::Personal { kind } if kind.is_empty() => {
                format!(
                    "{} {rel} has no type — stays with {}",
                    style.dim("·"),
                    step.spec.tool
                )
            }
            Action::Personal { kind } => {
                format!(
                    "{} {rel} is '{kind}' — stays with {}",
                    style.dim("·"),
                    step.spec.tool
                )
            }
        };
        text.push_str(&format!("    {line}\n"));
    }
    text.push('\n');
    text
}

fn done_text(steps: &[Step], settings: &Settings, home: Option<&str>, style: &Style) -> String {
    let copied = copies(steps);
    let mut text = String::new();
    if copied > 0 {
        text.push_str(&format!(
            "{} Copied {} into {}/; commit it so every agent reads {}\n",
            style.green("✓"),
            count(copied, "note", "notes"),
            settings.dir,
            if copied == 1 { "it" } else { "them" }
        ));
    }
    let kept: Vec<String> = steps
        .iter()
        .filter(|step| matches!(step.action, Action::Copy { .. } | Action::Held { .. }))
        .map(|step| format!("  {}\n", shown(&step.note.path, home)))
        .collect();
    if !kept.is_empty() {
        text.push_str(&format!(
            "\nThe tool's copies are unchanged. Once {}/ is committed, delete them and\ntheir lines in the tool's own index so the agent does not load each note twice:\n{}\n",
            settings.dir,
            kept.join("")
        ));
    }
    text
}
