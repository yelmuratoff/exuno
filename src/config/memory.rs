//! The project memory store `memory:` in `exuno.yaml` declares, and the
//! section sync adds to every agents file to point agents at it.

use crate::config::yaml_subset;
use crate::paths::{self, Paths};

pub const DEFAULT_DIR: &str = ".ai/memory";
pub const DEFAULT_INDEX: &str = "MEMORY.md";
pub const DEFAULT_TYPES: [&str; 2] = ["project", "reference"];

const SECTION_TEMPLATE: &str = include_str!("../../lib/templates/memory/section.md");

/// The `memory:` section of a project config, read once it says `enabled: true`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// The store directory, relative to the project root.
    pub dir: String,
    /// The index file name inside `dir`.
    pub index: String,
    /// The note types the store accepts; any other type stays in a tool's own memory.
    pub types: Vec<String>,
}

impl Settings {
    /// `None` unless `memory.enabled` is `true`; `Err` names a `memory.dir`
    /// or `memory.index` that would leave the project.
    pub fn from_config(config: &str) -> Result<Option<Self>, String> {
        if yaml_subset::value(config, "memory.enabled") != "true" {
            return Ok(None);
        }
        let raw_dir = yaml_subset::value(config, "memory.dir");
        let dir = match raw_dir.trim_end_matches('/') {
            "" => DEFAULT_DIR.to_string(),
            dir => dir.to_string(),
        };
        let plain = |text: &str, extra: &[char]| {
            !text.is_empty()
                && text
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c) || extra.contains(&c))
        };
        let segments: Vec<&str> = dir.split('/').collect();
        if paths::is_absolute(&dir)
            || !plain(&dir, &['/'])
            || segments.iter().any(|segment| {
                matches!(*segment, "" | "." | "..") || segment.eq_ignore_ascii_case(".git")
            })
        {
            return Err(format!(
                "memory.dir must be a plain folder inside the project (letters, digits, . _ - and /, no ., .. or .git part): {raw_dir}"
            ));
        }
        let index = match yaml_subset::value(config, "memory.index") {
            index if index.is_empty() => DEFAULT_INDEX.to_string(),
            index => index,
        };
        if !plain(&index, &[]) || index.starts_with('.') {
            return Err(format!(
                "memory.index must be a plain file name inside memory.dir: {index}"
            ));
        }
        let types = match yaml_subset::list(config, "memory.types") {
            types if types.is_empty() => DEFAULT_TYPES.iter().map(|t| t.to_string()).collect(),
            types => types,
        };
        Ok(Some(Self { dir, index, types }))
    }

    /// The store directory as an absolute engine path; `Err` when a symlink
    /// on the way carries it out of the project.
    pub fn store_dir(&self, paths: &Paths) -> Result<String, String> {
        let abs = paths.absolute(&self.dir);
        match paths.canonicalize_with_existing_ancestor(&abs) {
            Some(canonical) if paths::is_within(&canonical, &paths.root_canonical) => Ok(abs),
            _ => Err(format!(
                "memory.dir resolves outside the project: {}",
                self.dir
            )),
        }
    }

    /// The index as an absolute engine path `sync` may write; `Err` carries the
    /// refusal for a store outside the project or an index behind a link to a
    /// place sync never writes.
    pub fn index_output(&self, paths: &Paths) -> Result<String, String> {
        let index = format!("{}/{}", self.store_dir(paths)?, self.index);
        match paths.unsafe_output(&index, true) {
            Some(reason) => Err(crate::Error::UnsafeOutput {
                action: "write",
                path: self.index_path(),
                reason,
            }
            .to_string()),
            None => Ok(index),
        }
    }

    /// The index, relative to the project root.
    pub fn index_path(&self) -> String {
        format!("{}/{}", self.dir, self.index)
    }

    /// The `.gitattributes` line that merges parallel additions to the index
    /// without conflict markers; `from_config` keeps the path free of
    /// characters a pattern would read specially.
    pub fn gitattributes(&self) -> String {
        format!("{} merge=union", self.index_path())
    }

    pub fn accepts(&self, kind: &str) -> bool {
        self.types.iter().any(|accepted| accepted == kind)
    }

    /// The shipped agents-file section, filled with this store's paths and types.
    pub fn section(&self) -> String {
        SECTION_TEMPLATE
            .replace("{dir}", &self.dir)
            .replace("{index}", &self.index)
            .replace("{types}", &self.types.join(" or "))
    }
}

/// What sync appends to an agents file: the section, then `import`, a tool's
/// `targets.memory.import`, with `{index}` as the absolute `index` seen from
/// that file's directory.
pub fn agents_block(settings: &Settings, import: &str, agents_file: &str, index: &str) -> String {
    let mut block = format!("\n\n{}\n", settings.section().trim_end());
    if !import.is_empty() {
        let target = paths::relative(&paths::parent(agents_file), index);
        block.push_str(&format!("\n{}\n", import.replace("{index}", &target)));
    }
    block
}

/// `agents` with the last copy of `block` cut out, wherever later edits left
/// it; unchanged when it holds none.
pub fn without_agents_block(agents: &[u8], block: &[u8]) -> Vec<u8> {
    let found = (!block.is_empty())
        .then(|| {
            agents
                .windows(block.len())
                .rposition(|window| window == block)
        })
        .flatten();
    match found {
        Some(at) => [&agents[..at], &agents[at + block.len()..]].concat(),
        None => agents.to_vec(),
    }
}

/// Whether `text` has a line that is the section's heading.
pub fn has_section(text: &[u8]) -> bool {
    let heading = SECTION_TEMPLATE.lines().next().unwrap_or_default();
    String::from_utf8_lossy(text)
        .lines()
        .any(|line| line == heading)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> Settings {
        Settings::from_config("memory:\n  enabled: true\n")
            .unwrap()
            .unwrap()
    }

    #[test]
    fn memory_stays_off_until_enabled() {
        assert_eq!(Settings::from_config("tools: []\n"), Ok(None));
        assert_eq!(
            Settings::from_config("memory:\n  enabled: false\n"),
            Ok(None)
        );
    }

    #[test]
    fn enabled_memory_fills_every_default() {
        assert_eq!(
            settings(),
            Settings {
                dir: ".ai/memory".into(),
                index: "MEMORY.md".into(),
                types: vec!["project".into(), "reference".into()],
            }
        );
    }

    #[test]
    fn configured_paths_and_types_replace_the_defaults() {
        let config = "memory:\n  enabled: true\n  dir: notes/agents/\n  index: INDEX.md\n  types: [project]\n";
        let settings = Settings::from_config(config).unwrap().unwrap();
        assert_eq!(settings.dir, "notes/agents");
        assert_eq!(settings.index_path(), "notes/agents/INDEX.md");
        assert!(settings.accepts("project"));
        assert!(!settings.accepts("reference"));
    }

    #[test]
    fn a_store_outside_the_project_or_with_odd_characters_is_refused() {
        for dir in [
            "/tmp/memory",
            "../shared",
            ".ai/../../x",
            "..\\\\shared",
            "\\\\x",
            ".",
            "./notes",
            ".git/memory",
            ".GIT/memory",
            "a//b",
            "agent notes",
            "notes*",
            "[notes]",
        ] {
            let config = format!("memory:\n  enabled: true\n  dir: \"{dir}\"\n");
            assert!(Settings::from_config(&config).is_err(), "{dir}");
        }
        for index in ["sub/MEMORY.md", "MEMORY?.md", ".hidden.md", "MY INDEX.md"] {
            let config = format!("memory:\n  enabled: true\n  index: \"{index}\"\n");
            assert!(Settings::from_config(&config).is_err(), "{index}");
        }
    }

    #[test]
    fn plain_folders_and_names_are_accepted() {
        let config = "memory:\n  enabled: true\n  dir: docs/agent-memory_v2.d\n  index: INDEX.md\n";
        assert!(Settings::from_config(config).unwrap().is_some());
    }

    #[test]
    fn the_section_names_the_configured_store() {
        let config = "memory:\n  enabled: true\n  dir: docs/memory\n  types: [project, decision]\n";
        let section = Settings::from_config(config).unwrap().unwrap().section();
        assert!(section.starts_with("## Project Memory\n"), "{section}");
        assert!(section.contains("`docs/memory/`"), "{section}");
        assert!(section.contains("`docs/memory/MEMORY.md`"), "{section}");
        assert!(section.contains("project or decision"), "{section}");
        assert!(!section.contains('{'), "{section}");
    }

    #[test]
    fn the_gitattributes_line_marks_the_index_for_union_merges() {
        assert_eq!(
            settings().gitattributes(),
            ".ai/memory/MEMORY.md merge=union"
        );
    }

    #[test]
    fn the_agents_block_ends_with_an_import_relative_to_the_agents_file() {
        let index = "/p/.ai/memory/MEMORY.md";
        let block = agents_block(&settings(), "@{index}", "/p/CLAUDE.md", index);
        assert!(block.starts_with("\n\n## Project Memory\n"), "{block}");
        assert!(block.ends_with(".\n\n@.ai/memory/MEMORY.md\n"), "{block}");
        let nested = agents_block(&settings(), "@{index}", "/p/.claude-hub/CLAUDE.md", index);
        assert!(nested.ends_with("\n@../.ai/memory/MEMORY.md\n"), "{nested}");
    }

    #[test]
    fn without_an_import_the_block_is_the_section_alone() {
        let block = agents_block(&settings(), "", "/p/AGENTS.md", "/p/.ai/memory/MEMORY.md");
        assert_eq!(block, format!("\n\n{}", settings().section()));
    }

    #[test]
    fn the_agents_block_is_cut_out_even_with_text_after_it() {
        let block = agents_block(
            &settings(),
            "@{index}",
            "/p/CLAUDE.md",
            "/p/.ai/memory/MEMORY.md",
        );
        let synced = format!("# Agents\n{block}");
        assert_eq!(
            without_agents_block(synced.as_bytes(), block.as_bytes()),
            b"# Agents\n"
        );
        let appended = format!("# Agents\n{block}Always lint.\n");
        assert_eq!(
            without_agents_block(appended.as_bytes(), block.as_bytes()),
            b"# Agents\nAlways lint.\n"
        );
        let removed = b"# Agents\nNo section at all.\n";
        assert_eq!(without_agents_block(removed, block.as_bytes()), removed);
        assert_eq!(without_agents_block(removed, b""), removed);
    }

    #[test]
    fn an_edited_section_stays_and_still_reads_as_a_section() {
        let block = agents_block(&settings(), "", "/p/AGENTS.md", "/p/.ai/memory/MEMORY.md");
        let edited = format!("# Agents\n{}", block.replace("absolute dates", "any dates"));
        let left = without_agents_block(edited.as_bytes(), block.as_bytes());
        assert_eq!(left, edited.as_bytes());
        assert!(has_section(&left));
        assert!(!has_section(b"# Agents\nSee ## Project Memory below.\n"));
    }
}
