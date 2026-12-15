//! The per-tool passes: the personal and profile loops, `sync_tool`, its post-sync hook, and `cleanup_tool`.

use super::steps::{
    TaskWiring, mcp_overlay_path, prepared_mcp_bytes, sync_commands_step, sync_manifests_step,
    sync_memory_step, sync_payloads_step, sync_rules_step, sync_skills_step, sync_subagents_step,
    task_wiring,
};
use super::tools::{self, load_tool};
use super::{Run, Step, Stop, TARGET_KEYS, checkpoint, io};
use crate::config::tool::Tool;
use crate::engine::session::Session;
use crate::{
    config::payload, config::profiles, config::tasks, engine::file_ops, engine::manifests,
    engine::overlay,
};
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Dests {
    pub(super) agents: String,
    pub(super) rules: String,
    pub(super) skills: String,
    pub(super) commands: String,
    pub(super) subagents: String,
    pub(super) settings: String,
    pub(super) mcp: String,
    pub(super) hooks: String,
    pub(super) guard: String,
    pub(super) manifests: String,
}

/// `_run_personal_pass` and `_run_profile_passes`.
pub fn run_passes(s: &mut Session, run: &mut Run) -> Step {
    let config = run.config.as_deref().unwrap_or_default();
    for profile in &run.profiles {
        for slug in profiles::tools(config, profile) {
            if load_tool(s, &slug).flag("profile_supported") == Some(false) {
                s.log.error(&format!(
                    "{slug} reads project-root files and does not support config-home profiles"
                ));
                return Err(Stop(1));
            }
        }
    }
    check_shared_agents_dests(s, run)?;
    check_shared_mcp_dests(s, run)?;
    let mut slugs = run.tools.clone();
    order_shared_agents(s, &mut slugs);
    for slug in &slugs {
        if run.profile_tools.contains(slug) {
            continue;
        }
        run.total += 1;
        checkpoint(s)?;
        if run.enabled.contains(slug) {
            sync_tool(s, run, slug)?;
        } else {
            cleanup_tool(s, run, slug)?;
        }
        if run.printed {
            s.log.blank();
        }
    }

    let text = run.config.clone().unwrap_or_default();
    for profile in run.profiles.clone() {
        let tools: Vec<String> = profiles::tools(&text, &profile)
            .into_iter()
            .filter(|t| !t.is_empty())
            .collect();
        if tools.is_empty() {
            continue;
        }
        s.log.info(&format!("Profile: {profile}"));
        run.sources = run.base_sources.clone();
        let base_src = run.profile_parent_src.clone();
        overlay::setup_profile(s, &text, &profile, &base_src, &mut run.sources)
            .map_err(|e| io(s, e))?;
        for slug in tools {
            run.total += 1;
            checkpoint(s)?;
            sync_tool(s, run, &slug)?;
            if run.printed {
                s.log.blank();
            }
        }
        overlay::cleanup_profile(&mut s.ws).map_err(|e| io(s, e))?;
    }
    Ok(())
}

fn order_shared_agents(s: &mut Session, slugs: &mut [String]) {
    let mut positions: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (index, slug) in slugs.iter().enumerate() {
        let tool = load_tool(s, slug);
        let dest = resolve_one_dest(s, &tool, "agents", &tool.display_name());
        if !dest.is_empty() {
            positions.entry(dest).or_default().push(index);
        }
    }
    for indexes in positions.values().filter(|indexes| indexes.len() > 1) {
        let mut group: Vec<String> = indexes.iter().map(|index| slugs[*index].clone()).collect();
        group.sort_by_key(|slug| {
            load_tool(s, slug).value("targets.rules.inline_into_agents") == "true"
        });
        for (index, slug) in indexes.iter().zip(group) {
            slugs[*index] = slug;
        }
    }
}

fn check_shared_agents_dests(s: &mut Session, run: &Run) -> Step {
    let mut owners: BTreeMap<String, (String, String, Vec<u8>, Option<String>)> = BTreeMap::new();
    for slug in &run.tools {
        if !run.enabled.contains(slug)
            || run.profile_tools.contains(slug)
            || !run.selection.includes(slug)
        {
            continue;
        }
        let tool = load_tool(s, slug);
        let display = tool.display_name();
        let dest = resolve_one_dest(s, &tool, "agents", &display);
        if dest.is_empty() {
            continue;
        }
        let source = tool_source(s, &tool, "agents", &run.sources.agents, &display)?;
        if !s.ws.is_file(&source) {
            continue;
        }
        let bytes = s.ws.read(&source).map_err(|e| io(s, e))?;
        let memory = run
            .memory
            .as_ref()
            .filter(|_| tool.flag("targets.memory.enabled") != Some(false))
            .map(|_| tool.value("targets.memory.import"));
        if let Some((other_slug, other_source, other_bytes, other_memory)) = owners.get(&dest) {
            if other_bytes != &bytes {
                s.log.error(&format!(
                    "Agents destination {} is shared by {other_slug} ({}) and {slug} ({}), but their sources differ",
                    s.display(&dest),
                    s.display(other_source),
                    s.display(&source)
                ));
                return Err(Stop(1));
            }
            if other_memory != &memory {
                s.log.error(&format!(
                    "Agents destination {} is shared by {other_slug} and {slug}, but their targets.memory differ; give both the same targets.memory.enabled and import",
                    s.display(&dest)
                ));
                return Err(Stop(1));
            }
        } else {
            owners.insert(dest, (slug.clone(), source, bytes, memory));
        }
    }
    Ok(())
}

fn check_shared_mcp_dests(s: &mut Session, run: &Run) -> Step {
    let mut owners: BTreeMap<String, (String, String, Vec<u8>, bool)> = BTreeMap::new();
    for slug in &run.tools {
        if !run.enabled.contains(slug) || run.profile_tools.contains(slug) {
            continue;
        }
        let tool = load_tool(s, slug);
        let dest = resolve_one_dest(s, &tool, "mcp", &tool.display_name());
        if dest.is_empty() {
            continue;
        }
        let source = payload::resolve_source(s, &tool, "mcp").filter(|path| s.ws.is_file(path));
        let (bytes, shown) = match prepared_mcp_bytes(s, &tool, source.as_deref())? {
            Some(prepared) => {
                let overlay = s.display(&mcp_overlay_path(s, &tool));
                let shown = match (&source, prepared.overlay) {
                    (Some(source), true) => format!("{} + {overlay}", s.display(source)),
                    (Some(source), false) => s.display(source),
                    (None, _) => overlay,
                };
                (prepared.bytes, shown)
            }
            None => {
                let Some(source) = source else {
                    continue;
                };
                (
                    s.ws.read(&source).map_err(|e| io(s, e))?,
                    s.display(&source),
                )
            }
        };
        let keyed = tool.keyed("mcp", s.paths.root_is_home());
        if let Some((other_slug, other_shown, other_bytes, other_keyed)) = owners.get(&dest) {
            if *other_keyed != keyed {
                s.log.error(&format!(
                    "MCP destination {} is shared by {other_slug} and {slug}, but one owns it by key and the other whole; give both the same targets.mcp.ownership",
                    s.display(&dest)
                ));
                return Err(Stop(1));
            }
            if other_bytes != &bytes {
                s.log.error(&format!(
                    "MCP destination {} is shared by {other_slug} ({other_shown}) and {slug} ({shown}), but their sources differ",
                    s.display(&dest),
                ));
                return Err(Stop(1));
            }
        } else {
            owners.insert(dest, (slug.clone(), shown, bytes, keyed));
        }
    }
    Ok(())
}

/// `_resolve_one_dest`.
fn resolve_one_dest(s: &mut Session, tool: &Tool, key: &str, display: &str) -> String {
    if tool.flag(&format!("targets.{key}.enabled")) == Some(false) {
        return String::new();
    }
    let raw = tool.value(&format!("targets.{key}.dest"));
    if raw.is_empty() {
        return String::new();
    }
    let label = format!("targets.{key}.dest for {display}");
    s.paths
        .clone()
        .resolve_dest(&raw, &label, &mut s.log)
        .unwrap_or_default()
}

fn resolve_dests(s: &mut Session, tool: &Tool, display: &str) -> Dests {
    Dests {
        agents: resolve_one_dest(s, tool, "agents", display),
        rules: resolve_one_dest(s, tool, "rules", display),
        skills: resolve_one_dest(s, tool, "skills", display),
        commands: resolve_one_dest(s, tool, "commands", display),
        subagents: resolve_one_dest(s, tool, "subagents", display),
        settings: resolve_one_dest(s, tool, "settings", display),
        mcp: resolve_one_dest(s, tool, "mcp", display),
        hooks: resolve_one_dest(s, tool, "hooks", display),
        guard: resolve_one_dest(s, tool, "guard", display),
        manifests: resolve_one_dest(s, tool, "manifests", display),
    }
}

/// `resolve_source_path` as the steps call it: an unsafe root ends the run.
pub(super) fn source_path(s: &mut Session, raw: &str, label: &str) -> Result<String, Stop> {
    s.paths
        .clone()
        .resolve_source(raw, label, &mut s.log)
        .ok_or(Stop(1))
}

/// `_resolve_tool_src`.
pub(super) fn tool_source(
    s: &mut Session,
    tool: &Tool,
    key: &str,
    default: &str,
    display: &str,
) -> Result<String, Stop> {
    let configured = tool.value(&format!("targets.{key}.source"));
    let raw = if configured.is_empty() {
        default
    } else {
        &configured
    };
    source_path(s, raw, &format!("targets.{key}.source for {display}"))
}

/// `sync_tool`.
fn sync_tool(s: &mut Session, run: &mut Run, slug: &str) -> Step {
    let tool = load_tool(s, slug);
    let display = tool.display_name();
    if !run.selection.includes(slug) {
        run.skipped_names.push(display);
        run.skipped += 1;
        run.printed = false;
        return Ok(());
    }
    run.printed = true;
    let dests = resolve_dests(s, &tool, &display);
    s.log.info(&format!("Syncing {display}"));
    let wiring = task_wiring(s, run, &tool)?;

    let mut plain = None;
    if wiring.is_some() {
        let joined = overlay::setup_tasks(s, &run.sources).map_err(|e| io(s, e))?;
        plain = Some(std::mem::replace(&mut run.sources, joined));
    }
    let outcome = sync_steps(s, run, &tool, &dests, &display, wiring.as_ref());
    if let Some(plain) = plain {
        run.sources = plain;
    }
    outcome?;

    let post_sync = tool.value("post_sync");
    if !s.dry_run && !run_post_sync_hook(s, run, &display, &post_sync)? {
        s.log.error(&format!(
            "Sync failed because post-sync hook failed for {display}"
        ));
        return Err(Stop(1));
    }
    run.synced += 1;
    Ok(())
}

/// The steps of one tool's sync, reading `run.sources` as `sync_tool` set them.
fn sync_steps(
    s: &mut Session,
    run: &Run,
    tool: &Tool,
    dests: &Dests,
    display: &str,
    wiring: Option<&TaskWiring>,
) -> Step {
    if !dests.agents.is_empty() {
        let src = tool_source(s, tool, "agents", &run.sources.agents, display)?;
        file_ops::copy_file(s, &src, &dests.agents).map_err(|e| io(s, e))?;
    }
    checkpoint(s)?;
    sync_rules_step(s, run, tool, dests, display)?;
    checkpoint(s)?;
    sync_memory_step(s, run, tool, dests)?;
    checkpoint(s)?;
    let keep_task_skill = wiring.is_none() && wired_tool_shares_skills(s, run, tool, dests);
    sync_skills_step(s, run, tool, dests, display, keep_task_skill)?;
    checkpoint(s)?;
    sync_commands_step(s, run, tool, dests, display)?;
    checkpoint(s)?;
    if wiring.is_none() {
        remove_task_outputs(s, run, tool, dests, keep_task_skill)?;
        checkpoint(s)?;
    }
    sync_subagents_step(s, run, tool, dests, display)?;
    checkpoint(s)?;
    sync_manifests_step(s, tool, dests)?;
    checkpoint(s)?;
    sync_payloads_step(s, run, tool, dests, wiring)?;
    checkpoint(s)?;
    if !run.profile_tools.contains(&tool.slug) {
        remove_legacy_outputs(s, tool)?;
        checkpoint(s)?;
    }
    Ok(())
}

/// `run_post_sync_hook`: false when the hook ran and failed.
fn run_post_sync_hook(
    s: &mut Session,
    run: &Run,
    display: &str,
    command: &str,
) -> Result<bool, Stop> {
    if command.is_empty() {
        return Ok(true);
    }
    if run.skip_post_sync {
        s.log.info(&format!(
            "Skipping post-sync hook for {display} (EXUNO_SKIP_POST_SYNC=true)"
        ));
        return Ok(true);
    }
    if !run.allow_post_sync {
        s.log.warning(&format!(
            "Skipping post-sync hook for {display} (set EXUNO_ALLOW_POST_SYNC=true to enable)"
        ));
        return Ok(true);
    }
    s.log.info(&format!("Running post-sync hook: {command}"));
    let succeeded = std::process::Command::new("bash")
        .arg("-lc")
        .arg(command)
        .current_dir(&s.paths.root)
        .status()
        .is_ok_and(|status| status.success());
    checkpoint(s)?;
    if !succeeded {
        s.log.warning("Post-sync hook failed");
    }
    Ok(succeeded)
}

/// Removes what an earlier run generated at a target's `legacy_dest`, so a
/// tool that reads both its old and new paths does not load it twice.
fn remove_legacy_outputs(s: &mut Session, tool: &Tool) -> Step {
    for (key, abs) in tools::legacy_dests(s, tool) {
        let removed = file_ops::remove_recorded(s, &abs).map_err(|e| io(s, e))?;
        if removed == 0 {
            continue;
        }
        let verb = if s.dry_run { "Would remove" } else { "Removed" };
        s.log.step(&format!(
            "{verb} {removed} earlier output(s) from {}/ (targets.{key} moved)",
            s.display(&abs)
        ));
    }
    Ok(())
}

/// Removes the `long-task` skill and command an earlier sync wrote for a tool
/// that takes no task wiring now, where no source directory is left for the
/// ordinary prune to work from. `keep_task_skill` leaves the skill to the
/// wired tool that shares the skills folder.
fn remove_task_outputs(
    s: &mut Session,
    run: &Run,
    tool: &Tool,
    dests: &Dests,
    keep_task_skill: bool,
) -> Step {
    let name = tasks::NAME;
    let mut stale: Vec<String> = Vec::new();
    let configured = tool.value("targets.skills.source");
    let skills_source = if configured.is_empty() {
        run.sources.skills.clone()
    } else {
        configured
    };
    if !keep_task_skill && !dests.skills.is_empty() && source_missing(s, &skills_source) {
        stale.push(format!("{}/{name}", dests.skills));
    }
    if source_missing(s, &run.sources.commands) {
        if !dests.commands.is_empty() {
            let extension = if tool.value("targets.commands.format") == "toml" {
                ".toml".to_string()
            } else {
                let configured = tool.value("targets.commands.extension");
                if configured.is_empty() {
                    ".md".to_string()
                } else {
                    configured
                }
            };
            stale.push(format!("{}/{name}{extension}", dests.commands));
        } else if tool.value("targets.commands.as_skills") == "true" && !dests.skills.is_empty() {
            stale.push(format!("{}/command-{name}", dests.skills));
        }
    }
    for path in stale {
        let removed = file_ops::remove_recorded(s, &path).map_err(|e| io(s, e))?;
        if removed == 0 {
            continue;
        }
        let verb = if s.dry_run { "Would remove" } else { "Removed" };
        s.log.step(&format!(
            "{verb} {removed} earlier long-task output(s) at {}",
            s.display(&path)
        ));
    }
    Ok(())
}

fn source_missing(s: &Session, raw: &str) -> bool {
    raw.is_empty() || !s.ws.is_dir(&s.paths.absolute(raw))
}

/// Whether another enabled tool that takes the task wiring writes its skills
/// to `dests.skills`, selected in this run or not. A tool with an unknown
/// wiring counts as unwired here; its own turn reports it.
fn wired_tool_shares_skills(s: &Session, run: &Run, tool: &Tool, dests: &Dests) -> bool {
    if !run.tasks || dests.skills.is_empty() {
        return false;
    }
    run.enabled
        .iter()
        .filter(|slug| **slug != tool.slug)
        .map(|slug| load_tool(s, slug))
        .any(|other| {
            let raw = other.value("targets.skills.dest");
            matches!(tasks::wiring(&other), Ok(Some(_)))
                && other.flag("targets.skills.enabled") != Some(false)
                && !raw.is_empty()
                && s.paths.absolute(&raw) == dests.skills
        })
}

/// `cleanup_tool`: remove the outputs a disabled tool's earlier syncs recorded,
/// never a file nothing recorded or one below another tool's dest.
fn cleanup_tool(s: &mut Session, run: &mut Run, slug: &str) -> Step {
    let tool = load_tool(s, slug);
    let display = tool.display_name();
    run.skipped_names.push(display.clone());
    run.skipped += 1;
    run.printed = false;
    if run.cleanup != "true" {
        return Ok(());
    }
    let mut owned_paths: Vec<String> = Vec::new();
    for key in TARGET_KEYS {
        let raw = tool.value(&format!("targets.{key}.dest"));
        if raw.is_empty() {
            continue;
        }
        let label = format!("targets.{key}.dest for {display}");
        let Some(abs) = s.paths.clone().resolve_dest(&raw, &label, &mut s.log) else {
            continue;
        };
        if matches!(key, "settings" | "mcp") && tool.keyed(key, s.paths.root_is_home()) {
            if s.ws.is_file(&abs) && !run.protected.contains(&abs) {
                run.protected.push(abs.clone());
                if s.owned_before(&abs).is_some() {
                    s.log.step(&format!(
                        "Kept {} (the app writes to it too)",
                        s.display(&abs)
                    ));
                }
            }
            continue;
        }
        if key == "manifests" {
            owned_paths.extend(manifests::owned_paths(&s.ws, &s.tools_dir, &tool, &abs));
        } else {
            owned_paths.push(abs);
        }
    }
    owned_paths.retain(|path| !run.protected.contains(path));
    let has_history = owned_paths
        .iter()
        .any(|path| !file_ops::recorded_under(s, path).is_empty());
    if !has_history {
        return Ok(());
    }
    let mut cleaned = false;
    for path in owned_paths {
        if remove_recorded_outputs(s, &path, &run.protected).map_err(|e| io(s, e))? {
            cleaned = true;
        }
        if !s.dry_run && s.ws.exists(&path) && s.ws.is_dir(&path) {
            s.log.info(&format!(
                "Left {} in place: it holds files sync did not write",
                s.display(&path)
            ));
            run.printed = true;
        }
    }
    if cleaned {
        s.log.info(&format!("Cleaned up {display} (disabled)"));
        run.printed = true;
    }
    Ok(())
}

/// Removes the files at or below `path` the previous manifest records, except
/// those at or below a dest another tool claims, then the directories that
/// leaves empty; true when something went. A removal that fails, a refused
/// one through a link included, stops the sync as it does for an enabled tool.
fn remove_recorded_outputs(
    s: &mut Session,
    path: &str,
    protected: &[String],
) -> Result<bool, crate::Error> {
    let removed = file_ops::remove_recorded_outside(s, path, protected)?;
    if removed == 0 {
        return Ok(false);
    }
    let verb = if s.dry_run { "Would remove" } else { "Removed" };
    s.log.step(&format!(
        "{verb} {removed} recorded output(s) at {}",
        s.display(path)
    ));
    if !s.dry_run {
        let root = s.paths.root.clone();
        file_ops::remove_empty_parents(s, path, &root)?;
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use crate::engine::render::test_support::{file, project, text_of};
    use crate::engine::render::{Env, Selection, render, render_selected};
    use crate::engine::session::test_session;

    #[test]
    fn claude_renders_agents_rules_commands_payloads_and_the_engine_skill() {
        let mut s = project();
        file(
            &mut s,
            "/proj/.ai/agent_sync.yaml",
            "tools:\n  enabled: [claude]\n",
        );
        render(&mut s, &Env::default()).unwrap();
        assert_eq!(text_of(&s, "/proj/CLAUDE.md"), "# Agents\n");
        assert_eq!(text_of(&s, "/proj/.claude/rules/core.md"), "# Core\n");
        assert!(s.ws.is_file("/proj/.claude/commands/review.md"));
        assert!(s.ws.is_file("/proj/.claude/skills/exuno/SKILL.md"));
        assert!(s.ws.is_file("/proj/.claude/settings.json"));
        assert!(s.ws.is_file("/proj/.mcp.json"));
        assert!(s.ws.is_file("/proj/.claude/hooks/agentsync-guard.sh"));
        let touched: Vec<&str> = s.touched().iter().map(String::as_str).collect();
        assert!(touched.contains(&".claude/skills/exuno/references/maintenance.md"));
        assert!(!touched.contains(&"AGENTS.md"));
    }

    #[test]
    fn a_disabled_tool_is_cleaned_unless_an_enabled_tool_claims_the_dest() {
        let mut s = project();
        file(
            &mut s,
            "/proj/.ai/agent_sync.yaml",
            "tools:\n  enabled: [cursor]\n",
        );
        file(&mut s, "/proj/.codex/agents/x.toml", "x");
        file(&mut s, "/proj/.codex/agents/mine.toml", "mine");
        s.activate_manifest([".codex/agents/x.toml".to_string()].into());
        render(&mut s, &Env::default()).unwrap();
        assert!(!s.ws.exists("/proj/.codex/agents/x.toml"));
        assert_eq!(text_of(&s, "/proj/.codex/agents/mine.toml"), "mine");
        assert!(s.ws.is_file("/proj/AGENTS.md"));
        assert!(
            s.log
                .lines()
                .iter()
                .any(|(_, l)| l == "[INFO] Cleaned up OpenAI Codex (disabled)")
        );
    }

    #[test]
    fn an_active_profile_renders_its_variant_under_its_overlay() {
        let mut s = project();
        file(
            &mut s,
            "/proj/.ai/agent_sync.yaml",
            "tools:\n  enabled: [claude]\nprofiles:\n  hub:\n    active: true\n    tools: [claude-hub]\n",
        );
        file(
            &mut s,
            "/proj/.ai/src/tools/claude-hub.yaml",
            "base: claude\ntargets:\n  agents:\n    dest: \".claude-hub/CLAUDE.md\"\n  rules:\n    dest: \".claude-hub/rules\"\n",
        );
        file(&mut s, "/proj/.ai/profiles/hub/src/rules/hub.md", "# Hub\n");
        render(&mut s, &Env::default()).unwrap();
        assert!(s.ws.is_file("/proj/.claude-hub/rules/hub.md"));
        assert!(s.ws.is_file("/proj/.claude-hub/rules/core.md"));
        assert!(!s.ws.exists("/proj/.claude/rules/hub.md"));
        assert!(!s.ws.exists("/<agentsync-overlay>/profile"));
    }

    const OLD_TASK_OUTPUTS: [&str; 4] = [
        ".claude/skills/long-task/SKILL.md",
        ".claude/commands/long-task.md",
        ".agents/skills/long-task/SKILL.md",
        ".agents/skills/command-long-task/SKILL.md",
    ];

    #[test]
    fn task_outputs_go_when_no_source_directory_is_left() {
        let mut s = test_session();
        file(&mut s, "/proj/.ai/src/AGENTS.md", "# Agents\n");
        file(&mut s, "/proj/.ai/src/rules/core.md", "# Core\n");
        file(
            &mut s,
            "/proj/.ai/exuno.yaml",
            "tools:\n  enabled: [claude, codex]\nbase_skills: false\n",
        );
        for rel in OLD_TASK_OUTPUTS {
            file(&mut s, &format!("/proj/{rel}"), "old");
        }
        file(&mut s, "/proj/.claude/skills/mine/SKILL.md", "mine");
        s.activate_manifest(OLD_TASK_OUTPUTS.map(String::from).into());

        render(&mut s, &Env::default()).unwrap();

        for rel in OLD_TASK_OUTPUTS {
            assert!(!s.ws.exists(&format!("/proj/{rel}")), "{rel}");
        }
        assert_eq!(text_of(&s, "/proj/.claude/skills/mine/SKILL.md"), "mine");
        assert!(s.log.lines().iter().any(|(_, line)| {
            line.contains("Removed 1 earlier long-task output(s) at .claude/commands/long-task.md")
        }));
    }

    #[test]
    fn a_tool_sharing_the_skills_folder_does_not_take_the_task_skill_away() {
        let config = "tools:\n  enabled: [antigravity, codex]\ntasks:\n  enabled: true\n";
        let skill = "/proj/.agents/skills/long-task/SKILL.md";

        let mut first = project();
        file(&mut first, "/proj/.ai/exuno.yaml", config);
        render(&mut first, &Env::default()).unwrap();
        assert!(text_of(&first, skill).starts_with("---\nname: long-task\n"));

        for only in ["", "antigravity"] {
            let mut later = project();
            file(&mut later, "/proj/.ai/exuno.yaml", config);
            file(&mut later, skill, "old");
            later.activate_manifest([".agents/skills/long-task/SKILL.md".to_string()].into());
            let selection = Selection {
                only: only.into(),
                ..Selection::default()
            };
            render_selected(&mut later, &Env::default(), selection).unwrap();
            assert!(later.ws.is_file(skill), "{only:?}");
            assert!(
                !later
                    .log
                    .lines()
                    .iter()
                    .any(|(_, line)| line.contains("Removed: .agents/skills/long-task")),
                "{only:?}"
            );
        }
    }
}
