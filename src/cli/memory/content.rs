//! What a note's text says: the paths it names and the credentials it holds.

use std::path::Path;

use crate::paths::DiskText;

/// Paths in inline code under the home directory that point at nothing,
/// written `~/…` or in full. A system path in a note often describes another
/// machine, and a relative one names no root it is relative to, so neither is
/// checked. A path counts only when its first segment exists, so a slash
/// command (`/memory`) or an example home is not mistaken for one.
pub fn missing_paths(body: &str, home: Option<&Path>) -> Vec<String> {
    let Some(base) = home else {
        return Vec::new();
    };
    let home_text = base.disk_text();
    let home_text = home_text.trim_end_matches('/');
    let mut missing: Vec<String> = Vec::new();
    for token in inline_code(body) {
        let Some(path) = candidate(token) else {
            continue;
        };
        let rest = path
            .strip_prefix("~/")
            .or_else(|| path.strip_prefix(home_text)?.strip_prefix('/'));
        let Some(rest) = rest else {
            continue;
        };
        let mut segments = rest.split('/').filter(|segment| !segment.is_empty());
        let Some(first) = segments.next() else {
            continue;
        };
        if segments.next().is_none() || !base.join(first).exists() {
            continue;
        }
        if !base.join(rest).exists() && !missing.iter().any(|seen| seen == path) {
            missing.push(path.to_string());
        }
    }
    missing
}

/// The targets of `[[name]]` links in a note's prose, each once, without an
/// `|alias` or `#heading`. Code spans and fenced blocks are skipped, since a
/// note that explains the syntax shows `[[name]]` as an example.
pub fn wikilinks(body: &str) -> Vec<String> {
    let mut targets: Vec<String> = Vec::new();
    let mut fence: Option<(char, usize)> = None;
    for line in body.lines() {
        if fence.is_none() && is_indented_code(line) {
            continue;
        }
        let trimmed = line.trim_start();
        if let Some((mark, len)) = fence_run(trimmed) {
            match fence {
                None => fence = Some((mark, len)),
                Some((open, open_len))
                    if mark == open && len >= open_len && trimmed[len..].trim().is_empty() =>
                {
                    fence = None
                }
                Some(_) => {}
            }
            continue;
        }
        if fence.is_some() {
            continue;
        }
        for prose in outside_code_spans(line) {
            for (at, _) in prose.match_indices("[[") {
                if prose[..at].ends_with('!') {
                    continue;
                }
                let Some((inner, _)) = prose[at + 2..].split_once("]]") else {
                    continue;
                };
                let target = inner.split(['|', '#']).next().unwrap_or("");
                let target = target.trim().trim_end_matches('\\').trim();
                if !target.is_empty() && !targets.iter().any(|seen| seen == target) {
                    targets.push(target.to_string());
                }
            }
        }
    }
    targets
}

/// The marker and length of a line that opens or closes a fenced block.
fn fence_run(trimmed: &str) -> Option<(char, usize)> {
    let mark = trimmed.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let len = trimmed.chars().take_while(|c| *c == mark).count();
    (len >= 3).then_some((mark, len))
}

/// A line indented four spaces or a tab that is not a list item.
fn is_indented_code(line: &str) -> bool {
    if !(line.starts_with("    ") || line.starts_with('\t')) {
        return false;
    }
    let item = line.trim_start();
    let digits = item.bytes().take_while(u8::is_ascii_digit).count();
    let numbered =
        digits > 0 && (item[digits..].starts_with(". ") || item[digits..].starts_with(") "));
    !(item.starts_with("- ") || item.starts_with("* ") || item.starts_with("+ ") || numbered)
}

/// The parts of a line outside code spans, where a span closes on a backtick
/// run as long as the one that opened it.
fn outside_code_spans(line: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut at = 0;
    while let Some(offset) = line[at..].find('`') {
        let open = at + offset;
        let run = line[open..].bytes().take_while(|b| *b == b'`').count();
        let ticks = &line[open..open + run];
        let mut search = open + run;
        let mut close = None;
        while let Some(found) = line[search..].find(ticks) {
            let begin = search + found;
            let len = line[begin..].bytes().take_while(|b| *b == b'`').count();
            if len == run {
                close = Some(begin + run);
                break;
            }
            search = begin + len;
        }
        match close {
            Some(end) => {
                parts.push(&line[start..open]);
                start = end;
                at = end;
            }
            None => at = open + run,
        }
    }
    parts.push(&line[start..]);
    parts
}

/// Inline code spans outside fenced blocks: example output in a fence names
/// paths that never had to exist.
fn inline_code(body: &str) -> Vec<&str> {
    let mut spans = Vec::new();
    let mut fenced = false;
    for line in body.lines() {
        if line.trim_start().starts_with("```") || line.trim_start().starts_with("~~~") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        spans.extend(line.split('`').skip(1).step_by(2));
    }
    spans
}

/// The path a code span names, its `#anchor` and `:line[:col]` or
/// `:first-last` suffix dropped; `None` for a URL, a placeholder, glob, or
/// elided example (`...`, `…`, `..`), a command line, or anything without a
/// `/`.
fn candidate(token: &str) -> Option<&str> {
    let token = token.trim();
    let token = token.split_once('#').map_or(token, |(path, _)| path);
    let token = strip_position(token);
    let path_like = token.contains('/')
        && !token.contains("://")
        && !token.contains("..")
        && !token.contains('…')
        && !token.chars().any(char::is_whitespace)
        && !token.contains([
            '*', '?', '{', '}', '<', '>', '$', '[', ']', '(', ')', '|', '=', '"', '\'',
        ])
        && !token.starts_with('-');
    path_like.then_some(token.trim_end_matches('/'))
}

fn strip_position(token: &str) -> &str {
    let mut rest = token;
    for _ in 0..2 {
        match rest.rsplit_once(':') {
            Some((head, tail))
                if tail.starts_with(|c: char| c.is_ascii_digit())
                    && tail.bytes().all(|b| b.is_ascii_digit() || b == b'-') =>
            {
                rest = head;
            }
            _ => break,
        }
    }
    rest
}

/// The line numbers holding something shaped like a credential, by the
/// patterns `doctor` scans overrides with; the credential itself is dropped.
pub fn credential_lines(text: &str) -> Vec<usize> {
    crate::cli::doctor::secrets::scan_secrets(text.as_bytes())
        .iter()
        .filter_map(|hit| hit.split_once(':')?.0.parse().ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidates_are_slash_paths_without_placeholders() {
        assert_eq!(candidate("src/main.rs:42:7"), Some("src/main.rs"));
        assert_eq!(candidate("~/.claude/rules/"), Some("~/.claude/rules"));
        assert_eq!(candidate("~/docs/a.md#setup"), Some("~/docs/a.md"));
        assert_eq!(candidate("~/src/x.rs:10-20"), Some("~/src/x.rs"));
        for not_a_path in [
            "https://e.com/a/b",
            "cargo test --test memory",
            "<config dir>/projects",
            "$HOME/x/y",
            "tests/*.rs",
            "plain",
            "--profile/x",
            "a=b/c",
            "/var/folders/…",
            "~/.ai/.ai/src/...",
            "/../service",
        ] {
            assert_eq!(candidate(not_a_path), None, "{not_a_path}");
        }
    }

    #[test]
    fn fenced_blocks_hold_no_spans() {
        let body = "see `a/b`\n```\n`c/d`\n```\nand `e/f` or `g`\n";
        assert_eq!(inline_code(body), ["a/b", "e/f", "g"]);
    }

    #[test]
    fn wikilinks_read_prose_targets_once_without_alias_or_heading() {
        let body = "See [[a]] and [[ b | B ]], [[a#top]], [[]], `[[code]]`, [[open\n```\n[[fenced]]\n```\n[[c]]";
        assert_eq!(wikilinks(body), ["a", "b", "c"]);
    }

    #[test]
    fn wikilinks_skip_embeds_indented_code_and_longer_code_spans() {
        let body = "![[diagram.png]] ``a `[[span]]` b`` | [[d\\|D]] |\n\n    [[indented]]\n    ```\n[[after-indented-fence]]\n\n- top\n    - [[nested]]\n    2) [[numbered]]\n````\n~~~\n[[still-fenced]]\n````\n[[e]]";
        assert_eq!(
            wikilinks(body),
            ["d", "after-indented-fence", "nested", "numbered", "e"]
        );
    }

    #[test]
    fn only_home_paths_below_an_existing_first_segment_count() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src/cli")).unwrap();
        std::fs::write(dir.path().join("src/cli/mod.rs"), "").unwrap();
        let home = dir.path().disk_text();
        let body = format!(
            "`~/src/cli/mod.rs` `src/gone.rs` `origin/main` `/memory` `~/src/gone.rs:3` `{home}/src/old.rs` `/etc/nowhere/x` `~/nowhere/x`"
        );
        assert_eq!(
            missing_paths(&body, Some(dir.path())),
            ["~/src/gone.rs".to_string(), format!("{home}/src/old.rs")]
        );
        assert!(missing_paths(&body, None).is_empty());
    }

    #[test]
    fn a_credential_is_reported_by_line_only() {
        assert_eq!(
            credential_lines("ok\ntoken ghp_abcdefghijklmnopqrstuvwxyz0123456789\n"),
            [2]
        );
    }
}
