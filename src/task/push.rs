//! Finds `git push` in a shell command line and the directory each push runs in.

use crate::paths::is_absolute;

/// One `git ... push` in a command line: the values of its `-C` options, in order.
#[derive(Debug, PartialEq, Eq)]
pub struct Push {
    pub dirs: Vec<String>,
}

/// Every `git ... push` in `command`, left to right.
pub fn pushes(command: &str) -> Vec<Push> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(at) = find_git(command.as_bytes(), from) {
        match push_at(command, at) {
            Ok((push, end)) => {
                found.push(push);
                from = end;
            }
            Err(stopped) => from = stopped.max(at + 1),
        }
    }
    found
}

/// The directory `push` runs in when the shell stands in `cwd`. `None` when a
/// `-C` value needs the home directory and `home` has none.
pub fn directory(cwd: &str, push: &Push, home: &dyn Fn() -> Option<String>) -> Option<String> {
    let mut dir = cwd.to_owned();
    for value in &push.dirs {
        dir = if is_absolute(value) {
            value.clone()
        } else if value == "~" {
            home()?
        } else if let Some(rest) = value.strip_prefix("~/") {
            format!("{}/{rest}", home()?)
        } else {
            format!("{dir}/{value}")
        };
    }
    Some(dir)
}

fn find_git(bytes: &[u8], from: usize) -> Option<usize> {
    bytes
        .get(from..)?
        .windows(3)
        .position(|window| window == b"git")
        .map(|offset| from + offset)
}

fn push_at(command: &str, at: usize) -> Result<(Push, usize), usize> {
    let bytes = command.as_bytes();
    let starts_a_command = at.checked_sub(1).is_none_or(|before| {
        bytes
            .get(before)
            .is_some_and(|&byte| byte.is_ascii_whitespace() || b";&|(`/\\\"'".contains(&byte))
    });
    if !starts_a_command {
        return Err(at + 1);
    }
    let mut pos = at + 3;
    if bytes
        .get(pos..pos + 4)
        .is_some_and(|suffix| suffix.eq_ignore_ascii_case(b".exe"))
    {
        pos += 4;
    }
    if bytes
        .get(pos)
        .is_some_and(|&byte| byte == b'"' || byte == b'\'')
    {
        pos += 1;
    }
    let mut dirs = Vec::new();
    loop {
        pos = after_whitespace(bytes, pos).ok_or(pos)?;
        if is_push(bytes, pos) {
            return Ok((Push { dirs }, pos + 4));
        }
        let end = word_end(bytes, pos);
        let word = bytes.get(pos..end).ok_or(end)?;
        match word {
            b"-C" | b"-c" => {
                let start = after_whitespace(bytes, end).ok_or(end)?;
                let (value, next) = value_at(command, start).ok_or(start)?;
                if word == b"-C" {
                    dirs.push(value.to_owned());
                }
                pos = next;
            }
            _ if is_option(word) => pos = end,
            _ => return Err(pos),
        }
    }
}

fn after_whitespace(bytes: &[u8], pos: usize) -> Option<usize> {
    let run = bytes
        .get(pos..)?
        .iter()
        .take_while(|byte| byte.is_ascii_whitespace())
        .count();
    (run > 0).then_some(pos + run)
}

fn word_end(bytes: &[u8], pos: usize) -> usize {
    pos + bytes.get(pos..).map_or(0, |rest| {
        rest.iter()
            .take_while(|byte| !byte.is_ascii_whitespace())
            .count()
    })
}

fn is_push(bytes: &[u8], pos: usize) -> bool {
    bytes.get(pos..pos + 4).is_some_and(|word| word == b"push")
        && bytes
            .get(pos + 4)
            .is_none_or(|&byte| !(byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'))
}

fn is_option(word: &[u8]) -> bool {
    word.strip_prefix(b"--")
        .or_else(|| word.strip_prefix(b"-"))
        .and_then(|name| name.first())
        .is_some_and(u8::is_ascii_alphabetic)
}

fn value_at(command: &str, pos: usize) -> Option<(&str, usize)> {
    let bytes = command.as_bytes();
    let &first = bytes.get(pos)?;
    if (first == b'"' || first == b'\'')
        && let Some(offset) = bytes.get(pos + 1..)?.iter().position(|&byte| byte == first)
    {
        let close = pos + 1 + offset;
        if bytes.get(close + 1).is_none_or(u8::is_ascii_whitespace) {
            return Some((command.get(pos + 1..close)?, close + 1));
        }
    }
    let end = word_end(bytes, pos);
    Some((command.get(pos..end)?, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(command: &str) -> Vec<String> {
        pushes(command)
            .into_iter()
            .map(|push| push.dirs.join(" + "))
            .collect()
    }

    fn push(dirs: &[&str]) -> Push {
        Push {
            dirs: dirs.iter().map(|dir| dir.to_string()).collect(),
        }
    }

    #[test]
    fn a_push_is_found_in_these_commands() {
        let cases: &[(&str, &[&str])] = &[
            ("git push", &[""]),
            ("git push origin main", &[""]),
            ("git push --force", &[""]),
            ("cd a && git push origin main", &[""]),
            ("git -C /x push", &["/x"]),
            ("git -c x=y push", &[""]),
            ("git -c x=y -C /x --no-pager push", &["/x"]),
            ("/usr/bin/git push", &[""]),
            ("git --no-pager push", &[""]),
            ("git --git-dir=/x push", &[""]),
            ("git -C \"/x y\" push", &["/x y"]),
            ("git -C '/q' push", &["/q"]),
            ("git -C /a -C b push", &["/a + b"]),
            ("git -C ~/r push", &["~/r"]),
            ("git -C \"$PWD\" push", &["$PWD"]),
            (
                "git -C \"$(git rev-parse --show-toplevel)\" push",
                &["$(git rev-parse --show-toplevel)"],
            ),
            ("git -C C:\\repo push", &["C:\\repo"]),
            ("git -C \"a\"b push", &["\"a\"b"]),
            ("git -C /other status && git -C /p push", &["/p"]),
            ("git -c x git push", &[""]),
            ("(git push)", &[""]),
            ("`git push`", &[""]),
            ("env FOO=1 git push", &[""]),
            ("echo hi\ngit push", &[""]),
            ("echo hi\n  git push", &[""]),
            ("git\tpush", &[""]),
            ("git  push;echo done", &[""]),
            ("git push|cat", &[""]),
            ("a;git push", &[""]),
            ("a&&git push", &[""]),
            ("sh -c \"git push\"", &[""]),
            ("bash -c 'git push origin x'", &[""]),
            ("\"git\" push", &[""]),
            ("'git' push", &[""]),
            ("echo \"git push\"", &[""]),
            ("# git push", &[""]),
            ("\\git push", &[""]),
            ("git.exe push", &[""]),
            ("git.EXE push", &[""]),
            ("& \"C:\\Program Files\\Git\\cmd\\git.exe\" push", &[""]),
            ("git push && git -C /o push", &["", "/o"]),
            ("git push; git push", &["", ""]),
        ];
        for (command, expected) in cases {
            assert_eq!(found(command), *expected, "{command:?}");
        }
    }

    #[test]
    fn these_commands_hold_no_push() {
        let cases = [
            "",
            "git",
            "git status",
            "echo git pushover",
            "git log --grep push",
            "git push-foo",
            "git pushover",
            "git push_x",
            "git push2",
            "git stash push",
            "mygit push",
            "legit push",
            "gitpush",
            "git-push",
            "GIT push",
            "git.exex push",
            "git \"push\"",
            "git $FLAGS push",
            "git -C",
            "git -C /x",
            "git -C \"/x\"",
            "git -C push",
            "git -c push",
            "git - push",
            "git -- push",
            "git -1 push",
            "git --work-tree /x push",
            "git -c user.name=\"A B\" push",
            "gh pr create --title \"git pushed\"",
            "git \\\npush",
            "git -C /x\\ y push",
            "git -C \"/x y\"/z push",
            "git --git-dir /x push",
            "git -c \"git push\" status",
        ];
        for command in cases {
            assert!(pushes(command).is_empty(), "{command:?}");
        }
    }

    #[test]
    fn a_failed_candidate_hands_back_where_it_stopped_reading() {
        let command = format!("git{} status", " -c git".repeat(10_000));
        assert_eq!(push_at(&command, 0), Err(command.len() - "status".len()));
        assert!(pushes(&command).is_empty());
    }

    #[test]
    fn the_directory_follows_each_dash_c_in_order() {
        let home = || Some("/h".to_owned());
        let cases: &[(&str, &[&str], &str)] = &[
            ("/w", &[], "/w"),
            ("/w", &["/repo/b"], "/repo/b"),
            ("/w", &["sub/r"], "/w/sub/r"),
            ("/w", &["/x y"], "/x y"),
            ("/w", &["/a", "b"], "/a/b"),
            ("/w", &["x", "/abs", "y"], "/abs/y"),
            ("/w", &["~"], "/h"),
            ("/w", &["~/r"], "/h/r"),
            ("/w", &["/a", "~/r", "s"], "/h/r/s"),
            ("/w", &["~user/x"], "/w/~user/x"),
            ("/w", &["$PWD"], "/w/$PWD"),
            ("/w", &["C:/r"], "C:/r"),
            ("/w", &["C:\\r"], "C:\\r"),
            ("C:\\w", &["sub"], "C:\\w/sub"),
            ("C:\\w", &["D:\\r", "x"], "D:\\r/x"),
        ];
        for (cwd, dirs, expected) in cases {
            assert_eq!(
                directory(cwd, &push(dirs), &home).as_deref(),
                Some(*expected),
                "{cwd} {dirs:?}"
            );
        }
    }

    #[test]
    fn a_tilde_without_a_known_home_gives_no_directory() {
        let no_home = || -> Option<String> { None };
        assert_eq!(directory("/w", &push(&["~/r"]), &no_home), None);
        assert_eq!(directory("/w", &push(&["/a", "~"]), &no_home), None);

        let unasked = || -> Option<String> { panic!("the home directory was asked for") };
        assert_eq!(
            directory("/w", &push(&["/a", "b"]), &unasked),
            Some("/a/b".to_owned())
        );
    }
}
