//! The per-target steps of one tool: rules, skills, commands, subagents, payloads, and the OpenCode composition.

use std::collections::BTreeSet;

use super::passes::{Dests, source_path, tool_source};
use super::{Run, Step, Stop, io, tools};
use crate::config::memory;
use crate::config::skill_metadata;
use crate::config::tasks::{self, Wiring};
use crate::config::tool::Tool;
use crate::engine::filters::Filter;
use crate::engine::frontmatter;
use crate::engine::keyed;
use crate::engine::manifests;
use crate::engine::rules::{self, Conversion, RuleOptions};
use crate::engine::session::Session;
use crate::engine::skill_tree;
use crate::{
    Error, config::payload, engine::codex_toml, engine::file_ops, engine::json_keys,
    engine::mcp_home, engine::mcp_overlay, engine::opencode_json, paths, project,
};

pub(super) fn sync_rules_step(
    s: &mut Session,
    run: &Run,
    tool: &Tool,
    dests: &Dests,
    display: &str,
) -> Step {
    let src_agents = tool_source(s, tool, "agents", &run.sources.agents, display)?;
    let src_rules = tool_source(s, tool, "rules", &run.sources.rules, display)?;
    let filter = tool.target_filter("rules");

    if tool.value("targets.rules.inline_into_agents") == "true" && !dests.agents.is_empty() {
        if s.dry_run {
            s.log.step(&format!(
                "Would append rule references to {} (dry-run)",
                paths::leaf(&dests.agents)
            ));
        } else {
            inline_rules_into_agents(s, &src_rules, &dests.agents, &filter)?;
        }
    } else if !dests.rules.is_empty() {
        if tool.value("targets.rules.merge_to_file") == "true" {
            let prepend = (tool.value("targets.rules.prepend_agents") == "true"
                && s.ws.is_file(&src_agents))
            .then_some(src_agents.as_str());
            rules::merge_rules_to_file(s, &src_rules, &dests.rules, &filter, prepend)
                .map_err(|e| io(s, e))?;
        } else {
            let extension = tool.value("targets.rules.extension");
            let header = tool.value("targets.rules.header");
            let scoped_header = tool.value("targets.rules.scoped_header");
            let opts = RuleOptions {
                extension: &extension,
                header: &header,
                scoped_header: &scoped_header,
                filter: &filter,
            };
            rules::sync_rules(s, &src_rules, &dests.rules, &opts).map_err(|e| io(s, e))?;
            if tool.value("targets.rules.append_imports") == "true" && !s.dry_run {
                if dests.agents.is_empty() {
                    s.log.warning(&format!(
                        "Skipping append_imports for {display} because targets.agents.dest is missing"
                    ));
                } else {
                    rules::append_imports(s, &dests.agents, &dests.rules).map_err(|e| io(s, e))?;
                    s.log.step(&format!(
                        "Appended @rules imports to {}",
                        paths::leaf(&dests.agents)
                    ));
                }
            }
        }
    }

    if !dests.agents.is_empty()
        && !dests.rules.is_empty()
        && dests.agents.starts_with(&format!("{}/", dests.rules))
        && !s.dry_run
    {
        let _ = file_ops::copy_file(s, &src_agents, &dests.agents);
    }
    Ok(())
}

/// `_inline_rules_into_agents`.
fn inline_rules_into_agents(
    s: &mut Session,
    src_rules: &str,
    dest_agents: &str,
    filter: &Filter,
) -> Step {
    if !s.ws.is_dir(src_rules) {
        return Ok(());
    }
    let mut block = "\n\n## Rules\n\nThe following rule files define project constraints. Read them before making changes:\n\n"
        .as_bytes()
        .to_vec();
    for name in s.ws.glob(src_rules) {
        let path = format!("{src_rules}/{name}");
        if !name.ends_with(".md") || !s.ws.is_file(&path) || !filter.accepts(&name) {
            continue;
        }
        let bytes = s.ws.read(&path).map_err(|e| io(s, e))?;
        let title = crate::text::lines(&bytes)
            .into_iter()
            .find(|line| line.starts_with(b"#"))
            .map(|line| {
                let without_hashes = &line[line.iter().take_while(|b| **b == b'#').count()..];
                let spaces = without_hashes.iter().take_while(|b| **b == b' ').count();
                without_hashes[spaces..].to_vec()
            })
            .unwrap_or_default();
        block.extend_from_slice(format!("- `{name}` — ").as_bytes());
        block.extend(title);
        block.push(b'\n');
    }
    let rules_dir = if s.paths.root_is_home() {
        "~/.ai/src/rules/"
    } else {
        ".ai/src/rules/"
    };
    block.extend_from_slice(format!("\nFind all rules in `{rules_dir}`.\n").as_bytes());
    s.ws.append(dest_agents, &block).map_err(|e| io(s, e))?;
    s.record_write(dest_agents);
    s.log.step(&format!(
        "Appended rule references to {}",
        paths::leaf(dest_agents)
    ));
    Ok(())
}

fn skill_description(skill: &[u8]) -> Vec<u8> {
    skill_metadata::description(skill)
        .map(String::into_bytes)
        .unwrap_or_default()
}

/// `_inline_skills_into_file`.
fn inline_skills_into_file(
    s: &mut Session,
    src_skills: &str,
    target: &str,
    filter: &Filter,
) -> Step {
    let mut skills: Vec<_> = skill_tree::discover(&s.ws, src_skills)
        .skills
        .into_iter()
        .filter(|skill| filter.accepts_skill(skill))
        .collect();
    skills.sort_by(|a, b| a.category().cmp(b.category()));
    let mut entries = Vec::new();
    let mut category = "";
    for skill in &skills {
        if skill.category() != category {
            category = skill.category();
            if !entries.is_empty() {
                entries.push(b'\n');
            }
            entries.extend_from_slice(format!("### {category}\n\n").as_bytes());
        }
        let skill_file = format!("{src_skills}/{}/SKILL.md", skill.rel);
        let desc = skill_description(&s.ws.read(&skill_file).map_err(|e| io(s, e))?);
        entries.extend_from_slice(format!("- `{}`", skill.name).as_bytes());
        if !desc.is_empty() {
            entries.extend_from_slice(" — ".as_bytes());
            entries.extend(desc);
        }
        entries.push(b'\n');
    }
    if entries.is_empty() {
        return Ok(());
    }
    let mut block = "\n## Skills\n\nThe following skills provide step-by-step workflows. Find them in `.ai/src/skills/`:\n\n"
        .as_bytes()
        .to_vec();
    block.extend(entries);
    s.ws.append(target, &block).map_err(|e| io(s, e))?;
    s.record_write(target);
    s.log
        .step(&format!("Appended skill index to {}", paths::leaf(target)));
    Ok(())
}

/// Stops when two filtered skills share a name: every tool installs skills
/// flat by name, so one would silently replace the other.
fn refuse_skill_collisions(s: &mut Session, src: &str, filter: &Filter) -> Step {
    let filtered: Vec<_> = skill_tree::discover(&s.ws, src)
        .skills
        .into_iter()
        .filter(|skill| filter.accepts_skill(skill))
        .collect();
    let collisions = skill_tree::collisions(&filtered);
    if collisions.is_empty() {
        return Ok(());
    }
    let shown = s.display(src);
    for (name, rels) in collisions {
        let claims = rels
            .iter()
            .map(|rel| format!("{shown}/{rel}"))
            .collect::<Vec<_>>()
            .join(", ");
        s.log.error(&format!(
            "Skill name '{name}' is claimed by {claims}; every tool installs skills flat by name"
        ));
    }
    s.log.err(
        "  • Rename one skill of each pair: skill names are unique across categories".to_string(),
    );
    Err(Stop(1))
}

fn hidden_skills(run: &Run) -> Vec<String> {
    run.config
        .as_deref()
        .map(project::hidden_skills)
        .unwrap_or_default()
}

/// Stops when `skills.hide` lists an invalid name, or one a synced skill
/// carries: hiding by name would hide that skill too.
fn refuse_hidden_skill_names(
    s: &mut Session,
    src: &str,
    filter: &Filter,
    hidden: &[String],
) -> Step {
    if hidden.is_empty() {
        return Ok(());
    }
    let invalid: Vec<&str> = hidden
        .iter()
        .map(String::as_str)
        .filter(|name| !skill_metadata::valid_name(name))
        .collect();
    if !invalid.is_empty() {
        s.log.error(&format!(
            "skills.hide lists invalid skill name(s): {}",
            invalid.join(", ")
        ));
        s.log
            .err("  • Use lowercase letters, digits, and hyphens".to_string());
        return Err(Stop(1));
    }
    let shown = s.display(src);
    let claimed: Vec<String> = skill_tree::discover(&s.ws, src)
        .skills
        .into_iter()
        .filter(|skill| filter.accepts_skill(skill) && hidden.contains(&skill.name))
        .map(|skill| format!("{shown}/{}", skill.rel))
        .collect();
    if claimed.is_empty() {
        return Ok(());
    }
    s.log.error(&format!(
        "skills.hide names a skill this project syncs: {}",
        claimed.join(", ")
    ));
    s.log.err(
        "  • Tools hide skills by name, so rename the project skill or drop the name from skills.hide"
            .to_string(),
    );
    Err(Stop(1))
}

pub(super) fn sync_skills_step(
    s: &mut Session,
    run: &Run,
    tool: &Tool,
    dests: &Dests,
    display: &str,
    keep_task_skill: bool,
) -> Step {
    let src_skills = tool_source(s, tool, "skills", &run.sources.skills, display)?;
    let filter = tool.target_filter("skills");

    if !dests.skills.is_empty() {
        refuse_hidden_skill_names(s, &src_skills, &filter, &hidden_skills(run))?;
        refuse_skill_collisions(s, &src_skills, &filter)?;
        let mut effective = filter.excluding("command-*");
        if keep_task_skill
            && !skill_tree::discover(&s.ws, &src_skills)
                .skills
                .iter()
                .any(|skill| skill.name == tasks::NAME)
        {
            effective = effective.excluding(tasks::NAME);
        }
        file_ops::sync_skills_dir(s, &src_skills, &dests.skills, &effective)
            .map_err(|e| io(s, e))?;
        let written: Vec<String> = skill_tree::discover(&s.ws, &src_skills)
            .skills
            .into_iter()
            .filter(|skill| effective.accepts_skill(skill))
            .map(|skill| format!("{}/{}/SKILL.md", dests.skills, skill.name))
            .collect();
        return retain_frontmatter_keys(s, tool, "skills", &written);
    }
    if tool.value("targets.skills.inline_into_agents") == "true" && s.ws.is_dir(&src_skills) {
        refuse_hidden_skill_names(s, &src_skills, &filter, &hidden_skills(run))?;
        refuse_skill_collisions(s, &src_skills, &filter)?;
        let target = if !dests.agents.is_empty() {
            dests.agents.clone()
        } else if tool.value("targets.rules.merge_to_file") == "true" && s.ws.is_file(&dests.rules)
        {
            dests.rules.clone()
        } else {
            String::new()
        };
        if !target.is_empty() && !s.dry_run {
            inline_skills_into_file(s, &src_skills, &target, &filter)?;
        } else if s.dry_run {
            s.log.step("Would append skill index (dry-run)");
        }
    }
    Ok(())
}

pub(super) fn sync_commands_step(
    s: &mut Session,
    run: &Run,
    tool: &Tool,
    dests: &Dests,
    display: &str,
) -> Step {
    if run.sources.commands.is_empty() {
        return Ok(());
    }
    let filter = tool.target_filter("commands");
    let label = format!("source.commands for {display}");
    let src = source_path(s, &run.sources.commands, &label)?;
    if !s.ws.is_dir(&src) {
        return Ok(());
    }

    if !dests.commands.is_empty() {
        if tool.value("targets.commands.format") == "toml" {
            return rules::sync_converted(
                s,
                &src,
                &dests.commands,
                Conversion::CommandToml,
                &filter,
            )
            .map_err(|e| io(s, e));
        }
        let extension = tool.value("targets.commands.extension");
        let opts = RuleOptions {
            extension: &extension,
            header: "",
            scoped_header: "",
            filter: &filter,
        };
        rules::sync_rules(s, &src, &dests.commands, &opts).map_err(|e| io(s, e))?;
        let written: Vec<String> =
            s.ws.glob(&src)
                .into_iter()
                .filter(|name| {
                    name.ends_with(".md")
                        && filter.accepts(name)
                        && s.ws.is_file(&format!("{src}/{name}"))
                })
                .map(|name| match name.strip_suffix(".md") {
                    Some(stem) if !extension.is_empty() => {
                        format!("{}/{stem}{extension}", dests.commands)
                    }
                    _ => format!("{}/{name}", dests.commands),
                })
                .collect();
        return retain_frontmatter_keys(s, tool, "commands", &written);
    }
    if tool.value("targets.commands.as_skills") == "true" && !dests.skills.is_empty() {
        s.log
            .step("No native commands surface — generating skills (command-*) instead");
        return rules::sync_commands_as_skills(s, &src, &dests.skills, &filter)
            .map_err(|e| io(s, e));
    }
    if tool.value("targets.commands.inline_into_agents") == "true" {
        let target = if !dests.agents.is_empty() {
            dests.agents.clone()
        } else if tool.value("targets.rules.merge_to_file") == "true" && s.ws.is_file(&dests.rules)
        {
            dests.rules.clone()
        } else {
            String::new()
        };
        if !target.is_empty() && s.dry_run {
            s.log.step("Would append command index (dry-run)");
        } else if !target.is_empty() {
            s.log.step(&format!(
                "No native commands surface — appending command index to {}",
                paths::leaf(&target)
            ));
            rules::inline_commands_to_file(s, &src, &target, &filter).map_err(|e| io(s, e))?;
        }
    }
    Ok(())
}

/// `targets.<target>.frontmatter_keys`: each written file keeps only the
/// listed top-level frontmatter keys; one warning per target names the keys
/// dropped and how many files lost any.
fn retain_frontmatter_keys(s: &mut Session, tool: &Tool, target: &str, files: &[String]) -> Step {
    let keep: Vec<String> = tool
        .filter(&format!("targets.{target}.frontmatter_keys"))
        .split_whitespace()
        .map(str::to_string)
        .collect();
    if keep.is_empty() || s.dry_run {
        return Ok(());
    }
    let mut dropped_keys: BTreeSet<String> = BTreeSet::new();
    let mut filtered_files = 0usize;
    for path in files {
        if !s.ws.is_file(path) {
            continue;
        }
        let bytes = s.ws.read(path).map_err(|e| io(s, e))?;
        let result = match String::from_utf8(bytes) {
            Ok(text) => frontmatter::retain_keys(&text, &keep).map_err(|e| e.to_string()),
            Err(_) => Err("not UTF-8".to_string()),
        };
        let shown = s.display(path);
        let (filtered, dropped) = match result {
            Ok(done) => done,
            Err(reason) => {
                s.log.warning(&format!(
                    "Could not filter frontmatter in {shown} ({reason}); copied it unfiltered"
                ));
                continue;
            }
        };
        if dropped.is_empty() {
            continue;
        }
        dropped_keys.extend(dropped);
        filtered_files += 1;
        s.ws.write(path, filtered.into_bytes())
            .map_err(|e| io(s, e))?;
        s.record_write(path);
    }
    if filtered_files == 0 {
        return Ok(());
    }
    let key_noun = if dropped_keys.len() == 1 {
        "key"
    } else {
        "keys"
    };
    let singular = target.strip_suffix('s').unwrap_or(target);
    let file_noun = if filtered_files == 1 {
        singular
    } else {
        target
    };
    let keys = dropped_keys.into_iter().collect::<Vec<_>>().join(", ");
    s.log.warning(&format!(
        "{}: dropped frontmatter {key_noun} {keys} (allowlist targets.{target}.frontmatter_keys) from {filtered_files} {file_noun}",
        tool.display_name()
    ));
    Ok(())
}

pub(super) fn sync_memory_step(s: &mut Session, run: &Run, tool: &Tool, dests: &Dests) -> Step {
    let Some(settings) = &run.memory else {
        return Ok(());
    };
    if tool.flag("targets.memory.enabled") == Some(false) {
        return Ok(());
    }
    let target = if !dests.agents.is_empty() {
        dests.agents.clone()
    } else if tool.value("targets.rules.merge_to_file") == "true" && !dests.rules.is_empty() {
        dests.rules.clone()
    } else {
        return Ok(());
    };
    let leaf = paths::leaf(&target);
    let index = settings.index_path();
    if s.dry_run {
        s.log
            .step(&format!("Would point {leaf} at {index} (dry-run)"));
        return Ok(());
    }
    let written_this_run = s
        .paths
        .to_repo_relative(&target)
        .is_some_and(|rel| s.touched().contains(&rel));
    if !written_this_run {
        return Ok(());
    }
    let import = tool.value("targets.memory.import");
    let block = memory::agents_block(settings, &import, &target, &s.paths.absolute(&index));
    s.ws.append(&target, block.as_bytes())
        .map_err(|e| io(s, e))?;
    s.record_write(&target);
    s.log.step(&format!("Pointed {leaf} at {index}"));
    Ok(())
}

pub(super) fn sync_subagents_step(
    s: &mut Session,
    run: &Run,
    tool: &Tool,
    dests: &Dests,
    display: &str,
) -> Step {
    if dests.subagents.is_empty() || run.sources.subagents.is_empty() {
        return Ok(());
    }
    let label = format!("source.subagents for {display}");
    let src = source_path(s, &run.sources.subagents, &label)?;
    if !s.ws.is_dir(&src) {
        return Ok(());
    }
    let everything = Filter::default();
    let convert = |s: &mut Session, conversion| {
        rules::sync_converted(s, &src, &dests.subagents, conversion, &everything)
    };
    let result = match tool.value("targets.subagents.format").as_str() {
        "toml" => convert(s, Conversion::AgentToml),
        "amazonq_json" => convert(s, Conversion::AgentAmazonqJson),
        "opencode_md" => convert(s, Conversion::AgentOpencodeMd),
        "kiro_md" => convert(s, Conversion::AgentKiroMd),
        "antigravity_md" => convert(s, Conversion::AgentAntigravityMd),
        _ => {
            let extension = tool.value("targets.subagents.extension");
            let opts = RuleOptions {
                extension: &extension,
                header: "",
                scoped_header: "",
                filter: &everything,
            };
            rules::sync_rules(s, &src, &dests.subagents, &opts)
        }
    };
    result.map_err(|e| io(s, e))
}

/// Every template the filter accepts, filled and written below the dest; then
/// the outputs an earlier run recorded there that this run no longer writes go.
pub(super) fn sync_manifests_step(s: &mut Session, tool: &Tool, dests: &Dests) -> Step {
    if dests.manifests.is_empty() {
        return Ok(());
    }
    let Some(dir) = manifests::template_dir(&s.ws, &s.tools_dir, tool) else {
        return Ok(());
    };
    let filter = tool.target_filter("manifests");
    let value = |key: &str| {
        Some(tool.value(&format!("targets.manifests.vars.{key}"))).filter(|v| !v.is_empty())
    };
    let mut rendered = Vec::new();
    for rel in manifests::templates(&s.ws, &dir) {
        if !filter.accepts(&rel) {
            continue;
        }
        let template = format!("{dir}/{rel}");
        let bytes = s.ws.read(&template).map_err(|e| io(s, e))?;
        let filled = match String::from_utf8(bytes) {
            _ if manifests::has_control_char(&rel) => {
                Err("its path contains a control character".to_string())
            }
            Ok(text) => manifests::fill(&text, rel.ends_with(".json"), &value)
                .map_err(|reason| reason.to_string()),
            Err(_) => Err("it is not UTF-8".to_string()),
        };
        match filled {
            Ok(text) => rendered.push((format!("{}/{rel}", dests.manifests), text)),
            Err(reason) => {
                let error = Error::Manifest {
                    template: s.display(&template),
                    reason,
                };
                s.log.error(&error.to_string());
                return Err(Stop(1));
            }
        }
    }

    if !s.dry_run {
        for (path, text) in &rendered {
            s.ws.create_dir_all(&paths::parent(path))
                .map_err(|e| io(s, e))?;
            s.ws.write(path, text.clone().into_bytes())
                .map_err(|e| io(s, e))?;
            s.record_write(path);
        }
    }
    let mut removed = 0;
    for owned in manifests::owned_paths(&s.ws, &s.tools_dir, tool, &dests.manifests) {
        if s.dry_run {
            removed += file_ops::recorded_under(s, &owned)
                .iter()
                .filter(|file| !rendered.iter().any(|(path, _)| path == *file))
                .count();
            continue;
        }
        let went = file_ops::remove_recorded(s, &owned).map_err(|e| io(s, e))?;
        if went > 0 {
            file_ops::remove_empty_parents(s, &owned, &dests.manifests).map_err(|e| io(s, e))?;
        }
        removed += went;
    }
    let suffix = if s.dry_run { " (dry-run)" } else { "" };
    s.log.step(&format!(
        "{}/ → {}/ {}{suffix}",
        s.display(&dir),
        s.display(&dests.manifests),
        file_ops::counts(rendered.len(), removed)
    ));
    Ok(())
}

/// The task hooks one tool takes in this run: the file they join and the
/// shipped entries.
pub(super) struct TaskWiring {
    target: Wiring,
    fragment: &'static str,
}

/// What `tasks.enabled` gives `tool`: `None` with the key off and for a tool
/// that takes no task hooks. A wiring this build cannot serve stops the run.
pub(super) fn task_wiring(
    s: &mut Session,
    run: &Run,
    tool: &Tool,
) -> Result<Option<TaskWiring>, Stop> {
    if !run.tasks {
        return Ok(None);
    }
    let display = tool.display_name();
    let target = match tasks::wiring(tool) {
        Ok(Some(target)) => target,
        Ok(None) => return Ok(None),
        Err(value) => {
            s.log.error(&tasks::unknown_wiring(&display, &value));
            return Err(Stop(1));
        }
    };
    let Some(fragment) = tasks::fragment(tool) else {
        s.log
            .error(&format!("Exuno ships no task hooks for {display}"));
        s.log.err(format!(
            "  • Remove targets.tasks.wiring from .ai/src/tools/{}.yaml",
            tool.slug
        ));
        return Err(Stop(1));
    };
    if target == Wiring::Settings && tool.composed() {
        s.log.error(&format!(
            "Task hooks cannot join the settings of {display}: that file is composed with its MCP servers"
        ));
        s.log
            .err("  • Set targets.tasks.wiring: hooks for this tool".to_string());
        return Err(Stop(1));
    }
    Ok(Some(TaskWiring { target, fragment }))
}

/// `text` with the shipped task entries joined in, for the JSON file at `dest`.
fn wire_tasks(s: &mut Session, dest: &str, text: &str, fragment: &str) -> Result<String, Stop> {
    let shown = s.display(dest);
    if keyed::Format::of(dest) != Some(keyed::Format::Json) {
        s.log.error(&format!(
            "Cannot wire task hooks into {shown}: only a JSON file can take them"
        ));
        s.log.err(
            "  • Point targets.tasks.wiring at a JSON target, or set targets.tasks.enabled: false for this tool"
                .to_string(),
        );
        return Err(Stop(1));
    }
    let home_fragment = (cfg!(target_os = "macos") && s.paths.root_is_home())
        .then(|| tasks::home_fragment(fragment));
    let fragment = home_fragment.as_deref().unwrap_or(fragment);
    json_keys::with_fragment(text, fragment).map_err(|reason| {
        s.log
            .error(&format!("Cannot wire task hooks into {shown}: {reason}"));
        s.log
            .err("  • Fix the source of that file, then re-run sync".to_string());
        Stop(1)
    })
}

/// The settings and MCP sources a tool's payload pass reads, whether each
/// target's file is owned by key, the skills its settings hide, and the task
/// hooks its settings take.
struct Payload {
    settings: Option<String>,
    mcp: Option<String>,
    mcp_label: &'static str,
    keyed_settings: bool,
    keyed_mcp: bool,
    hidden: Option<HiddenSkills>,
    tasks: Option<&'static str>,
}

impl Payload {
    /// What joined the settings source, for the line that reports the write.
    fn joined(&self) -> &'static str {
        match (self.hidden.is_some(), self.tasks.is_some()) {
            (true, true) => "skills.hide + tasks",
            (false, true) => "tasks",
            _ => "skills.hide",
        }
    }
}

/// The settings entries that keep a tool from loading the `skills.hide`
/// skills: every name set to `value` under the dotted `key`.
struct HiddenSkills {
    key: String,
    value: String,
    names: Vec<String>,
}

impl HiddenSkills {
    fn apply(&self, s: &mut Session, dest: &str, text: &str) -> Result<String, Stop> {
        let shown = s.display(dest);
        if keyed::Format::of(dest) != Some(keyed::Format::Json) {
            s.log.error(&format!(
                "Cannot hide skills in {shown}: only a JSON settings file can list them"
            ));
            s.log.err(
                "  • Drop targets.settings.hide_skills_key from this tool, or empty skills.hide"
                    .to_string(),
            );
            return Err(Stop(1));
        }
        json_keys::with_values(text, &self.key, &self.names, &self.value).map_err(|reason| {
            s.log
                .error(&format!("Cannot hide skills in {shown}: {reason}"));
            s.log
                .err("  • Fix the settings source, then re-run sync".to_string());
            Stop(1)
        })
    }
}

pub(super) fn sync_payloads_step(
    s: &mut Session,
    run: &Run,
    tool: &Tool,
    dests: &Dests,
    wiring: Option<&TaskWiring>,
) -> Step {
    check_ownership_values(s, tool)?;
    let source = |s: &mut Session, resource: &str, dest: &str| {
        if dest.is_empty() {
            return None;
        }
        payload::resolve_source(s, tool, resource).filter(|path| s.ws.is_file(path))
    };
    let key = tool.value("targets.settings.hide_skills_key");
    let names = hidden_skills(run);
    let mcp = source(s, "mcp", &dests.mcp);
    let (mcp, mcp_label) = overlaid_mcp(s, tool, &dests.mcp, mcp)?;
    let sources = Payload {
        settings: source(s, "settings", &dests.settings),
        mcp,
        mcp_label,
        keyed_settings: !dests.settings.is_empty() && tools::keyed(s, tool, "settings"),
        keyed_mcp: !dests.mcp.is_empty() && tools::keyed(s, tool, "mcp"),
        hidden: (!key.is_empty() && !names.is_empty()).then(|| HiddenSkills {
            key,
            value: tool.value("targets.settings.hide_skills_value"),
            names,
        }),
        tasks: wiring
            .filter(|wiring| wiring.target == Wiring::Settings)
            .map(|wiring| wiring.fragment),
    };
    if sources.hidden.is_some() && sources.settings.is_none() {
        s.log.warning(&format!(
            "skills.hide has no settings file to land in for {}",
            tool.display_name()
        ));
    }
    let mut wired = sources.tasks.is_some() && sources.settings.is_some();
    match tool.value("targets.mcp.format").as_str() {
        "codex_toml" => sync_codex_payload(s, tool, dests, &sources)?,
        "opencode_json" => sync_opencode_payload(s, tool, dests, &sources)?,
        _ => sync_copied_payloads(s, tool, dests, &sources)?,
    }

    for (resource, dest) in [("hooks", &dests.hooks), ("guard", &dests.guard)] {
        if dest.is_empty() {
            continue;
        }
        if let Some(src) = payload::resolve_source(s, tool, resource).filter(|p| s.ws.is_file(p)) {
            if resource == "hooks"
                && let Some(wiring) = wiring.filter(|wiring| wiring.target == Wiring::Hooks)
            {
                let text = read_text(s, Some(&src), "hooks")?;
                let text = wire_tasks(s, dest, &text, wiring.fragment)?;
                write_joined(s, &src, dest, text, "tasks")?;
                wired = true;
                continue;
            }
            file_ops::copy_file(s, &src, dest).map_err(|e| io(s, e))?;
            if resource == "guard" && !s.dry_run {
                s.ws.make_executable(dest).map_err(|e| io(s, e))?;
            }
        }
    }
    if let Some(wiring) = wiring
        && !wired
    {
        s.log.warning(&format!(
            "tasks.enabled has no {} file to land in for {}",
            wiring.target.target(),
            tool.display_name()
        ));
    }
    Ok(())
}

fn check_ownership_values(s: &mut Session, tool: &Tool) -> Step {
    for resource in ["settings", "mcp"] {
        let ownership = tool.value(&format!("targets.{resource}.ownership"));
        if !matches!(ownership.as_str(), "" | "auto" | "keys" | "file") {
            s.log.error(&format!(
                "Unknown targets.{resource}.ownership for {}: {ownership} (expected auto, keys, or file)",
                tool.display_name()
            ));
            return Err(Stop(1));
        }
    }
    Ok(())
}

fn sync_codex_payload(s: &mut Session, tool: &Tool, dests: &Dests, p: &Payload) -> Step {
    if !dests.settings.is_empty() && !dests.mcp.is_empty() && dests.settings != dests.mcp {
        s.log
            .error("Codex settings and MCP destinations must match");
        return Err(Stop(1));
    }
    let dest = if dests.settings.is_empty() {
        &dests.mcp
    } else {
        &dests.settings
    };
    if dest.is_empty() || (p.settings.is_none() && p.mcp.is_none()) {
        return Ok(());
    }
    if p.keyed_settings || p.keyed_mcp {
        let desired = codex_text(s, p.settings.as_deref(), p.mcp.as_deref(), true)?;
        return merge_keyed(s, dest, &desired, "Codex settings and MCP");
    }
    guard_whole_file(s, tool, "settings", dest)?;
    match (&p.mcp, &p.settings) {
        (Some(mcp), _) => compose_codex(s, p.settings.as_deref(), mcp, dest),
        (None, Some(settings)) => file_ops::copy_file(s, settings, dest).map_err(|e| io(s, e)),
        (None, None) => Ok(()),
    }
}

fn sync_opencode_payload(s: &mut Session, tool: &Tool, dests: &Dests, p: &Payload) -> Step {
    let Some(settings) = &p.settings else {
        return Ok(());
    };
    if p.keyed_settings || p.hidden.is_some() {
        let mut desired = match &p.mcp {
            Some(mcp) => opencode_text(s, settings, mcp)?,
            None => read_text(s, Some(settings), "settings")?,
        };
        if let Some(hidden) = &p.hidden {
            desired = hidden.apply(s, &dests.settings, &desired)?;
        }
        if p.keyed_settings {
            return merge_keyed(s, &dests.settings, &desired, "OpenCode settings and MCP");
        }
        guard_whole_file(s, tool, "settings", &dests.settings)?;
        return write_joined(s, settings, &dests.settings, desired, p.joined());
    }
    guard_whole_file(s, tool, "settings", &dests.settings)?;
    match &p.mcp {
        Some(mcp) => {
            let label = p.mcp_label;
            compose_opencode(s, settings, mcp, &dests.settings, label)
        }
        None => file_ops::copy_file(s, settings, &dests.settings).map_err(|e| io(s, e)),
    }
}

fn sync_copied_payloads(s: &mut Session, tool: &Tool, dests: &Dests, p: &Payload) -> Step {
    if let Some(settings) = &p.settings {
        if p.keyed_settings || p.hidden.is_some() || p.tasks.is_some() {
            let mut desired = read_text(s, Some(settings), "settings")?;
            if let Some(hidden) = &p.hidden {
                desired = hidden.apply(s, &dests.settings, &desired)?;
            }
            if let Some(fragment) = p.tasks {
                desired = wire_tasks(s, &dests.settings, &desired, fragment)?;
            }
            if p.keyed_settings {
                let what = match p.tasks {
                    Some(_) => format!("{} + {}", s.display(settings), p.joined()),
                    None => s.display(settings),
                };
                merge_keyed(s, &dests.settings, &desired, &what)?;
            } else {
                guard_whole_file(s, tool, "settings", &dests.settings)?;
                write_joined(s, settings, &dests.settings, desired, p.joined())?;
            }
        } else {
            guard_whole_file(s, tool, "settings", &dests.settings)?;
            file_ops::copy_file(s, settings, &dests.settings).map_err(|e| io(s, e))?;
        }
    }
    if let Some(mcp) = &p.mcp {
        if p.keyed_mcp {
            let desired = read_text(s, Some(mcp), "MCP source")?;
            let what = s.display(mcp);
            merge_keyed(s, &dests.mcp, &desired, &what)?;
        } else {
            guard_whole_file(s, tool, "mcp", &dests.mcp)?;
            let label = p.mcp_label;
            file_ops::copy_file_noted(s, mcp, &dests.mcp, label).map_err(|e| io(s, e))?;
        }
    }
    Ok(())
}

/// The whole file at `dest` written from `text`, which `src` became once
/// `joined` (the `skills.hide` entries, the task hooks, or both) joined it.
fn write_joined(s: &mut Session, src: &str, dest: &str, text: String, joined: &str) -> Step {
    let line = format!("{} + {joined} → {}", s.display(src), s.display(dest));
    if s.dry_run {
        s.log.step(&format!("{line} (dry-run)"));
        return Ok(());
    }
    s.ws.create_dir_all(&paths::parent(dest))
        .map_err(|e| io(s, e))?;
    s.ws.remove(dest).map_err(|e| io(s, e))?;
    s.ws.write(dest, text.into_bytes()).map_err(|e| io(s, e))?;
    s.record_write(dest);
    s.log.step(&line);
    Ok(())
}

fn mcp_label(s: &Session, tool: &Tool, mcp: &str) -> &'static str {
    payload::describe_source(&s.tools_dir, &s.paths.root, mcp, &tool.slug, "mcp")
}

/// The MCP source a tool's payload pass reads and its label: `base` itself,
/// or `base` with the tool's `mcp.overlay.json` merged in, staged under the
/// overlay root at the overlay's repo-relative path.
fn overlaid_mcp(
    s: &mut Session,
    tool: &Tool,
    dest: &str,
    base: Option<String>,
) -> Result<(Option<String>, &'static str), Stop> {
    let label = base.as_deref().map_or("", |path| mcp_label(s, tool, path));
    if dest.is_empty() {
        return Ok((base, label));
    }
    let Some(prepared) = prepared_mcp_bytes(s, tool, base.as_deref())? else {
        return Ok((base, label));
    };
    let shown = match (&base, prepared.overlay) {
        (Some(base), false) => s.display(base),
        _ => s.display(&mcp_overlay_path(s, tool)),
    };
    let staged = format!("{}/mcp/{shown}", paths::OVERLAY_ROOT);
    s.ws.create_dir_all(&paths::parent(&staged))
        .map_err(|e| io(s, e))?;
    s.ws.write(&staged, prepared.bytes).map_err(|e| io(s, e))?;
    if !prepared.overlay {
        return Ok((Some(staged), label));
    }
    let label = match label {
        "override" => "override + overlay",
        "shared" => "shared + overlay",
        "legacy" => "legacy + overlay",
        "declared" => "declared + overlay",
        "base" => "base + overlay",
        _ => "overlay",
    };
    Ok((Some(staged), label))
}

pub(super) fn mcp_overlay_path(s: &Session, tool: &Tool) -> String {
    format!("{}/{}/{}", s.tools_dir, tool.slug, mcp_overlay::FILE)
}

/// The MCP source a tool's config takes, when it differs from `base` itself.
pub(super) struct PreparedMcp {
    pub bytes: Vec<u8>,
    /// Whether the tool's `mcp.overlay.json` was merged in.
    pub overlay: bool,
}

/// `base` with the tool's `mcp.overlay.json` merged in and, in a config home,
/// each `~/` path spelled out (`mcp_home`); `None` when neither changes it.
pub(super) fn prepared_mcp_bytes(
    s: &mut Session,
    tool: &Tool,
    base: Option<&str>,
) -> Result<Option<PreparedMcp>, Stop> {
    let merged = overlaid_mcp_bytes(s, tool, base)?;
    let overlay = merged.is_some();
    let home = match s.paths.home() {
        Some(home) if s.paths.root_is_home() || !tool.value("profile_home").is_empty() => {
            home.to_string()
        }
        _ => return Ok(merged.map(|bytes| PreparedMcp { bytes, overlay })),
    };
    let bytes = match (merged, base) {
        (Some(bytes), _) => bytes,
        (None, Some(path)) => s.ws.read(path).map_err(|e| io(s, e))?,
        (None, None) => return Ok(None),
    };
    Ok(match mcp_home::expand(&bytes, &home) {
        Some(bytes) => Some(PreparedMcp { bytes, overlay }),
        None => overlay.then_some(PreparedMcp { bytes, overlay }),
    })
}

/// The bytes of `base` with the tool's `mcp.overlay.json` merged in, or
/// `None` when the tool has no overlay.
fn overlaid_mcp_bytes(
    s: &mut Session,
    tool: &Tool,
    base: Option<&str>,
) -> Result<Option<Vec<u8>>, Stop> {
    let overlay = mcp_overlay_path(s, tool);
    if !s.ws.is_file(&overlay) {
        return Ok(None);
    }
    let base_bytes = match base {
        Some(path) => s.ws.read(path).map_err(|e| io(s, e))?,
        None => Vec::new(),
    };
    let patch = s.ws.read(&overlay).map_err(|e| io(s, e))?;
    let shown = s.display(&overlay);
    let merged = mcp_overlay::apply(&base_bytes, &patch).map_err(|reason| {
        s.log.error(&format!("Cannot apply {shown}: {reason}"));
        s.log
            .err("  • Fix the overlay, then re-run sync".to_string());
        Stop(1)
    })?;
    Ok(Some(merged))
}

fn read_text(s: &mut Session, path: Option<&str>, what: &str) -> Result<String, Stop> {
    let bytes = match path {
        Some(path) => s.ws.read(path).map_err(|e| io(s, e))?,
        None => Vec::new(),
    };
    String::from_utf8(bytes).map_err(|_| {
        s.log.error(&format!("Cannot read {what}: it is not UTF-8"));
        Stop(1)
    })
}

/// The settings text with the MCP source composed in, as `config.toml` takes
/// it; `keyed` picks the hint for settings that still hold `mcp_servers`.
fn codex_text(
    s: &mut Session,
    settings: Option<&str>,
    mcp: Option<&str>,
    keyed: bool,
) -> Result<String, Stop> {
    let settings_text = read_text(s, settings, "settings")?;
    let Some(mcp) = mcp else {
        return Ok(settings_text);
    };
    let mcp_bytes = s.ws.read(mcp).map_err(|e| io(s, e))?;
    codex_toml::compose(&settings_text, &mcp_bytes).map_err(|reason| {
        s.log
            .error(&format!("Cannot compose Codex config: {reason}"));
        if codex_toml::settings_claim_mcp(&settings_text) {
            s.log.err(
                "  • Move the [mcp_servers] tables into the MCP source as JSON, then re-run sync"
                    .into(),
            );
            s.log.err(if keyed {
                "  • Servers the Codex app manages need no source: delete them from settings and they stay in the live config".into()
            } else {
                "  • Or keep them in settings: set targets.mcp.enabled: false in .ai/src/tools/codex.yaml".into()
            });
        }
        Stop(1)
    })
}

/// A whole-file write over a file the previous sync owned by key would drop
/// what the tool itself wrote there; it takes `--force`.
fn guard_whole_file(s: &mut Session, tool: &Tool, resource: &str, dest: &str) -> Step {
    if dest.is_empty() || s.owned_before(dest).is_none() || s.force {
        return Ok(());
    }
    let shown = s.display(dest);
    let headline = format!(
        "{shown} is owned by key; owning the whole file drops what {} wrote there",
        tool.display_name()
    );
    if s.dry_run {
        s.log
            .warning(&format!("A real sync would stop: {headline}"));
    } else {
        s.log.error(&headline);
    }
    let force = s.log.command("exuno sync --force");
    s.log.err(format!(
        "  • Set targets.{resource}.ownership: keys in .ai/src/tools/{}.yaml, or run {force} to own the whole file",
        tool.slug
    ));
    if s.dry_run { Ok(()) } else { Err(Stop(1)) }
}

/// `desired`, the document the file would otherwise get whole, merged into
/// the live `dest` by key; every key the tool itself wrote stays as it is.
fn merge_keyed(s: &mut Session, dest: &str, desired: &str, what: &str) -> Step {
    let shown = s.display(dest);
    let Some(format) = keyed::Format::of(dest) else {
        s.log.error(&format!(
            "Cannot own {shown} by key: only TOML and JSON files can be"
        ));
        return Err(Stop(1));
    };
    let live = if s.ws.is_file(dest) {
        read_text(s, Some(dest), &shown)?
    } else {
        String::new()
    };
    let previous = s.owned_before(dest).cloned();
    let merged = keyed::merge(format, &live, desired, previous.as_ref()).map_err(|reason| {
        s.log.error(&format!("Cannot merge into {shown}: {reason}"));
        s.log
            .err("  • Fix that file or its source, then re-run sync".into());
        Stop(1)
    })?;
    let conflicts: Vec<_> = merged
        .drifted
        .iter()
        .filter(|key| !previous.as_ref().is_some_and(|owned| owned.contains(key)))
        .collect();
    if !conflicts.is_empty() && !s.force {
        let count = conflicts.len();
        let noun = if count == 1 { "key" } else { "keys" };
        let headline =
            format!("{shown} differs from .ai/src in {count} {noun} sync has not owned before:");
        if s.dry_run {
            s.log
                .warning(&format!("A real sync would stop: {headline}"));
        } else {
            s.log.error(&headline);
        }
        for key in conflicts {
            s.log.err(format!("      {}", keyed::display(key)));
        }
        let force = s.log.command("exuno sync --force");
        s.log.err(format!(
            "  • Omit these keys from your source to keep them local, or run {force} to overwrite them from .ai/src"
        ));
        if !s.dry_run {
            return Err(Stop(1));
        }
    }
    if s.dry_run {
        s.log.step(&format!(
            "Would merge the owned keys of {what} → {shown} (dry-run)"
        ));
        return Ok(());
    }
    let text = if s.ws.is_file(dest) {
        merged.text
    } else {
        desired.to_string()
    };
    if !s.ws.is_file(dest) || text != live {
        s.ws.create_dir_all(&paths::parent(dest))
            .map_err(|e| io(s, e))?;
        s.ws.replace_atomically(dest, text.into_bytes())
            .map_err(|e| io(s, e))?;
    }
    s.record_write(dest);
    s.record_owned(dest, merged.owned);
    s.log.step(&format!("{what} → {shown} (owned keys only)"));
    Ok(())
}

fn compose_codex(s: &mut Session, settings: Option<&str>, mcp: &str, dest: &str) -> Step {
    let composed = codex_text(s, settings, Some(mcp), false)?;
    if s.dry_run {
        s.log.step(&format!(
            "Would compose Codex settings and MCP → {} (dry-run)",
            s.display(dest)
        ));
        return Ok(());
    }
    s.ws.create_dir_all(&paths::parent(dest))
        .map_err(|e| io(s, e))?;
    s.ws.replace_atomically(dest, composed.into_bytes())
        .map_err(|e| io(s, e))?;
    s.record_write(dest);
    s.log
        .step(&format!("Codex settings and MCP → {}", s.display(dest)));
    Ok(())
}

fn opencode_text(s: &mut Session, settings: &str, mcp: &str) -> Result<String, Stop> {
    let settings_text =
        String::from_utf8_lossy(&s.ws.read(settings).map_err(|e| io(s, e))?).into_owned();
    let mcp_text = String::from_utf8_lossy(&s.ws.read(mcp).map_err(|e| io(s, e))?).into_owned();
    opencode_json::compose(&settings_text, &mcp_text).map_err(|failure| {
        let (settings_disp, mcp_disp) = (s.display(settings), s.display(mcp));
        s.log.error(&format!(
            "Cannot compose OpenCode config from {settings_disp} and {mcp_disp}: {}",
            failure.message
        ));
        Stop(failure.code)
    })
}

/// `sync_opencode_config`; `mcp_label` is `describe_source`'s word for where
/// the MCP half came from, shown on the written line.
fn compose_opencode(
    s: &mut Session,
    settings: &str,
    mcp: &str,
    dest: &str,
    mcp_label: &str,
) -> Step {
    let note = if mcp_label.is_empty() {
        String::new()
    } else {
        format!(" (mcp: {mcp_label})")
    };
    match opencode_text(s, settings, mcp) {
        Err(stop) => Err(stop),
        Ok(_) if s.dry_run => {
            s.log.step(&format!(
                "Would compose OpenCode settings and MCP → {}{note} (dry-run)",
                s.display(dest)
            ));
            Ok(())
        }
        Ok(composed) => {
            s.ws.create_dir_all(&paths::parent(dest))
                .map_err(|e| io(s, e))?;
            s.ws.remove(dest).map_err(|e| io(s, e))?;
            s.ws.write(dest, composed.into_bytes())
                .map_err(|e| io(s, e))?;
            s.record_write(dest);
            let line = format!(
                "{} + {} → {}{note}",
                s.display(settings),
                s.display(mcp),
                s.display(dest)
            );
            s.log.step(&line);
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::skill_description;
    use crate::engine::render::test_support::{file, project, text_of};
    use crate::engine::render::{Env, Stop, render};
    use crate::engine::session::Session;

    #[test]
    fn inline_indexes_follow_the_agents_copy_for_codex() {
        let mut s = project();
        file(
            &mut s,
            "/proj/.ai/agent_sync.yaml",
            "tools:\n  enabled: [codex]\n",
        );
        render(&mut s, &Env::default()).unwrap();
        let agents = text_of(&s, "/proj/AGENTS.md");
        assert!(agents.starts_with("# Agents\n\n\n## Rules\n"));
        assert!(agents.contains("- `core.md` — Core\n"));
        assert!(s.ws.is_file("/proj/.agents/skills/command-review/SKILL.md"));
    }

    #[test]
    fn skill_descriptions_read_scalars_and_fold_block_strings() {
        assert_eq!(
            skill_description(b"---\nname: a\ndescription: Does A\n---\n"),
            b"Does A"
        );
        assert_eq!(
            skill_description(b"---\ndescription: >\n  Folded first\n  second\nname: x\n---\n"),
            b"Folded first second"
        );
        assert_eq!(skill_description(b"---\ndescription: >-\n  x\n---\n"), b"x");
        assert_eq!(
            skill_description(b"---\ndescription: \"Quoted: yes\"\n---\n"),
            b"Quoted: yes"
        );
        assert_eq!(skill_description(b"no frontmatter\n"), b"");
    }

    const TASKS_ON: &str = "tasks:\n  enabled: true\n";

    fn logged(s: &Session, line: &str) -> bool {
        s.log.lines().iter().any(|(_, l)| l == line)
    }

    #[test]
    fn an_unknown_task_wiring_value_stops_the_sync() {
        let mut s = project();
        file(
            &mut s,
            "/proj/.ai/exuno.yaml",
            &format!("tools:\n  enabled: [claude]\n{TASKS_ON}"),
        );
        file(
            &mut s,
            "/proj/.ai/src/tools/claude.yaml",
            "targets:\n  tasks:\n    wiring: plugin\n",
        );
        assert_eq!(render(&mut s, &Env::default()).map(drop), Err(Stop(1)));
        assert!(logged(
            &s,
            "[ERROR] Unknown targets.tasks.wiring for Claude Code: plugin (expected settings or hooks)"
        ));

        let mut off = project();
        file(
            &mut off,
            "/proj/.ai/exuno.yaml",
            "tools:\n  enabled: [claude]\n",
        );
        file(
            &mut off,
            "/proj/.ai/src/tools/claude.yaml",
            "targets:\n  tasks:\n    wiring: plugin\n",
        );
        assert!(render(&mut off, &Env::default()).is_ok());
    }

    #[test]
    fn task_hooks_cannot_join_composed_settings() {
        let mut s = project();
        file(
            &mut s,
            "/proj/.ai/exuno.yaml",
            &format!("tools:\n  enabled: [codex]\n{TASKS_ON}"),
        );
        file(
            &mut s,
            "/proj/.ai/src/tools/codex.yaml",
            "targets:\n  tasks:\n    wiring: settings\n",
        );
        assert_eq!(render(&mut s, &Env::default()).map(drop), Err(Stop(1)));
        assert!(logged(
            &s,
            "[ERROR] Task hooks cannot join the settings of OpenAI Codex: that file is composed with its MCP servers"
        ));
    }

    #[test]
    fn a_tool_without_shipped_task_hooks_cannot_be_wired() {
        let mut s = project();
        file(
            &mut s,
            "/proj/.ai/exuno.yaml",
            &format!("tools:\n  enabled: [cursor]\n{TASKS_ON}"),
        );
        file(
            &mut s,
            "/proj/.ai/src/tools/cursor.yaml",
            "targets:\n  tasks:\n    wiring: hooks\n",
        );
        assert_eq!(render(&mut s, &Env::default()).map(drop), Err(Stop(1)));
        assert!(logged(&s, "[ERROR] Exuno ships no task hooks for Cursor"));
    }

    #[test]
    fn task_hooks_cannot_join_a_source_with_comments() {
        let mut s = project();
        file(
            &mut s,
            "/proj/.ai/exuno.yaml",
            &format!("tools:\n  enabled: [claude]\n{TASKS_ON}"),
        );
        file(
            &mut s,
            "/proj/.ai/src/tools/claude/settings.json",
            "{\n  // mine\n  \"model\": \"x\"\n}\n",
        );
        assert_eq!(render(&mut s, &Env::default()).map(drop), Err(Stop(1)));
        assert!(logged(
            &s,
            "[ERROR] Cannot wire task hooks into .claude/settings.json: the source has comments, which JSON does not allow"
        ));
        assert!(!s.ws.exists("/proj/.claude/settings.json"));
    }
}
