//! The plan file: the task ids and titles in its headings, and its hash.

use std::path::Path;
use std::process::Command;

use crate::Error;
use crate::paths::DiskText;

/// Task ids and titles from `Task <id>` headings of any level, in document order.
///
/// An id is letters and digits joined by dots and must contain a digit; headings
/// inside fenced code blocks are ignored.
///
/// Fails with `Error::TaskUsage` naming the line of a code fence that never closes,
/// because it would hide every later task.
pub fn parse_tasks(plan_md: &str) -> Result<Vec<(String, String)>, Error> {
    Ok(sections(plan_md)?
        .into_iter()
        .map(|s| (s.id.to_owned(), s.title.to_owned()))
        .collect())
}

pub(super) struct Section<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub preamble: &'a str,
    pub text: &'a str,
}

pub(super) fn sections(plan_md: &str) -> Result<Vec<Section<'_>>, Error> {
    let mut headings = Vec::new();
    let mut in_fence = false;
    let mut fence_line = 0;
    let mut offset = 0;
    for (index, line) in plan_md.split_inclusive('\n').enumerate() {
        let start = offset;
        offset += line.len();
        if line.starts_with("```") {
            in_fence = !in_fence;
            if in_fence {
                fence_line = index + 1;
            }
        }
        if in_fence {
            continue;
        }
        let Some(rest) = heading_rest(line) else {
            continue;
        };
        let Some(id) = task_id(rest) else {
            continue;
        };
        if !id.bytes().any(|b| b.is_ascii_digit()) {
            continue;
        }
        let title = rest[id.len()..].trim_start();
        let title = title.strip_prefix(':').unwrap_or(title).trim();
        headings.push((id, title, start));
    }
    if in_fence {
        return Err(Error::TaskUsage(format!(
            "the code fence opened at line {fence_line} of plan.md never closes and hides the Task headings after it; close it and approve again"
        )));
    }
    let preamble = &plan_md[..headings.first().map_or(plan_md.len(), |h| h.2)];
    Ok(headings
        .iter()
        .enumerate()
        .map(|(i, &(id, title, start))| {
            let end = headings.get(i + 1).map_or(plan_md.len(), |h| h.2);
            Section {
                id,
                title,
                preamble,
                text: plan_md[start..end].trim_end(),
            }
        })
        .collect())
}

fn is_blank(c: char) -> bool {
    c == ' ' || c == '\t'
}

fn heading_rest(line: &str) -> Option<&str> {
    let after_hashes = line.trim_start_matches('#');
    if after_hashes.len() == line.len() {
        return None;
    }
    let after_gap = after_hashes.trim_start_matches(is_blank);
    if after_gap.len() == after_hashes.len() {
        return None;
    }
    let after_word = after_gap.strip_prefix("Task")?;
    let rest = after_word.trim_start_matches(is_blank);
    (rest.len() != after_word.len()).then_some(rest)
}

fn task_id(rest: &str) -> Option<&str> {
    let mut end = alphanumeric_run(rest);
    if end == 0 {
        return None;
    }
    while rest[end..].starts_with('.') {
        let run = alphanumeric_run(&rest[end + 1..]);
        if run == 0 {
            break;
        }
        end += 1 + run;
    }
    Some(&rest[..end])
}

fn alphanumeric_run(text: &str) -> usize {
    text.bytes().take_while(u8::is_ascii_alphanumeric).count()
}

/// The git blob hash of the file at `path`, taken with `git hash-object` in the
/// file's directory. The file does not need to be tracked.
pub fn plan_hash(path: &Path) -> Result<String, Error> {
    let name = path
        .file_name()
        .ok_or_else(|| Error::TaskInternal(format!("{} has no file name", path.disk_text())))?;
    let dir = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .arg("hash-object")
        .arg("--")
        .arg(name)
        .output()
        .map_err(Error::task_internal)?;
    if !output.status.success() {
        return Err(Error::TaskInternal(format!(
            "git hash-object {} failed: {}",
            path.disk_text(),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_tasks_ignores_fenced_headings_and_ids_without_digit() {
        let plan = "\
# Plan

### Task 1: First thing
body

## Task 2.1 Nested id, no colon
```
### Task 9: hidden in a fence
```
### Task Alpha: no digit in the id
#### Task 3b:   Padded title
Task 4: not a heading
### Tasks 5: wrong word
";
        assert_eq!(
            parse_tasks(plan).unwrap(),
            [
                ("1".to_owned(), "First thing".to_owned()),
                ("2.1".to_owned(), "Nested id, no colon".to_owned()),
                ("3b".to_owned(), "Padded title".to_owned()),
            ]
        );
    }

    #[test]
    fn parse_tasks_rejects_an_unclosed_fence_naming_its_line() {
        let plan = "### Task 1: A\n```\n### Task 2: B\n";
        let err = parse_tasks(plan).unwrap_err();
        assert!(matches!(err, Error::TaskUsage(_)));
        assert!(err.to_string().contains("line 2"), "{err}");
    }

    #[test]
    fn a_heading_is_a_task_only_in_these_spellings() {
        let cases: [(&str, Option<(&str, &str)>); 20] = [
            ("#\tTask\t7:\tTabbed", Some(("7", "Tabbed"))),
            ("######## Task 9: eight hashes", Some(("9", "eight hashes"))),
            ("###   Task   12   Wide gaps  ", Some(("12", "Wide gaps"))),
            ("### Task 1", Some(("1", ""))),
            ("### Task 1:", Some(("1", ""))),
            ("### Task 1 : spaced colon", Some(("1", "spaced colon"))),
            ("### Task 1:: double", Some(("1", ": double"))),
            ("### Task 1.: trailing dot", Some(("1", ".: trailing dot"))),
            ("### Task 1..2 x", Some(("1", "..2 x"))),
            ("### Task v.2: dotted", Some(("v.2", "dotted"))),
            ("### Task 2-b: hyphen", Some(("2", "-b: hyphen"))),
            ("### Task 3é: accent", Some(("3", "é: accent"))),
            ("### Task a.b: letters only", None),
            ("### Task : no id", None),
            ("#Task 1: no space after the hashes", None),
            (" ### Task 1: indented", None),
            ("### Task1: no space before the id", None),
            ("### task 1: lowercase", None),
            ("### Tasks 1: wrong word", None),
            ("# # Task 1: second hash after a space", None),
        ];
        for (line, expected) in cases {
            let found = parse_tasks(line).unwrap();
            let expected: Vec<(String, String)> = expected
                .into_iter()
                .map(|(id, title)| (id.to_owned(), title.to_owned()))
                .collect();
            assert_eq!(found, expected, "{line:?}");
        }
    }

    #[test]
    fn parse_tasks_reads_crlf_plans() {
        assert_eq!(
            parse_tasks("### Task 1: A\r\n```\r\n### Task 9: hidden\r\n```\r\n### Task 2: B\r\n")
                .unwrap(),
            [
                ("1".to_owned(), "A".to_owned()),
                ("2".to_owned(), "B".to_owned())
            ]
        );
    }

    #[test]
    fn only_a_fence_at_column_zero_hides_headings() {
        assert_eq!(
            parse_tasks("  ```\n### Task 1: A\n  ```\n~~~\n### Task 2: B\n~~~\n")
                .unwrap()
                .len(),
            2
        );
        assert!(
            parse_tasks("```rust\n### Task 1: A\n```\n")
                .unwrap()
                .is_empty()
        );
    }
}
