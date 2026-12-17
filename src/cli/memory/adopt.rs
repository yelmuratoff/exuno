//! `memory adopt`: copies the notes a tool keeps of this project into the
//! project's own store when the store accepts their type; the next `sync`
//! lists them in the store's index. The tool's copies stay as they are; exuno
//! writes only inside the project.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

use super::content;
use super::store::{Note, Spec, Store};
use super::{Found, count, put, shown};
use crate::Error;
use crate::config::memory::Settings;
use crate::engine::staging;
use crate::output::style::Style;
use crate::project::Project;

/// What adopting one note of a tool's store does.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Action {
    /// Copy it into the store.
    Copy,
    /// The store already holds the same file.
    Held,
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
        for note in notes {
            let credential = content::credential_lines(&note.text).first().copied();
            let action = if !settings.accepts(&note.kind) {
                Action::Personal {
                    kind: note.kind.clone(),
                }
            } else if let Some(line) = credential {
                Action::Withheld { line }
            } else {
                match held.get(note.rel.as_str()) {
                    Some(text) if *text == note.text => Action::Held,
                    Some(_) => Action::Conflict,
                    None => {
                        held.insert(&note.rel, &note.text);
                        Action::Copy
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

/// How many notes `plan` would copy, for `doctor`.
pub(super) fn copies(steps: &[Step]) -> usize {
    steps
        .iter()
        .filter(|step| matches!(step.action, Action::Copy))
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
    if !found.specs.iter().any(|spec| spec.project_store) {
        return refuse(err, &format!("{} is not a usable store", settings.dir));
    }
    let store_dir = request.root.join(&settings.dir);
    let steps = plan(found, &settings);
    put(
        out,
        plan_text(&steps, &settings, request.home, style).as_bytes(),
    )?;
    if copies(&steps) == 0 {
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
    apply(&steps, &store_dir)?;
    put(
        out,
        done_text(&steps, &settings, request.home, style).as_bytes(),
    )?;
    Ok(0)
}

fn apply(steps: &[Step], store_dir: &Path) -> Result<(), Error> {
    for step in steps {
        if !matches!(step.action, Action::Copy) {
            continue;
        }
        let dest = store_dir.join(&step.note.rel);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| Error::io(parent, e))?;
        }
        let bytes = std::fs::read(&step.note.path).map_err(|e| Error::io(&step.note.path, e))?;
        staging::create_beside(&dest, &bytes)?;
    }
    Ok(())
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
            Action::Copy => format!("{} {rel} → {dir}/{rel}", style.green("✓")),
            Action::Held => format!("{} {rel} is already in {dir}/", style.green("✓")),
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
            "{} Copied {} into {}/; run exuno sync to list {} in {}, then commit the store\n",
            style.green("✓"),
            count(copied, "note", "notes"),
            settings.dir,
            if copied == 1 { "it" } else { "them" },
            settings.index
        ));
    }
    let kept: Vec<String> = steps
        .iter()
        .filter(|step| matches!(step.action, Action::Copy | Action::Held))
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
