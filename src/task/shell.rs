//! The platform shell a verify command runs in, and the end of its process tree on a timeout.

use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use crate::engine::staging::write_beside;
use crate::error::Error;

const TIMEOUT_EXIT: i32 = 124;
const POLL: Duration = Duration::from_millis(20);
#[cfg(unix)]
const KILL_GRACE: Duration = Duration::from_secs(5);
#[cfg(unix)]
const SIGNAL_EXIT_BASE: i32 = 128;

/// Runs `command` through the platform shell in `dir`, stdin closed, stdout and stderr appended to `log`.
/// When it outlives `timeout`, ends its process group on Unix, and on Windows the processes
/// `taskkill /T` reaches from its pid. Returns the exit status: 124 for a timeout, on Unix
/// 128 plus the signal for a signal death. On Windows a command with a line break inside
/// is refused with `Error::TaskUsage`.
pub fn run(
    command: &str,
    dir: &Path,
    log: File,
    timeout: Duration,
    warn: &mut dyn Write,
) -> Result<i32, Error> {
    tracked(command, dir, log, timeout, warn, None)
}

pub(super) fn tracked(
    command: &str,
    dir: &Path,
    log: File,
    timeout: Duration,
    warn: &mut dyn Write,
    pid_path: Option<&Path>,
) -> Result<i32, Error> {
    let mut child = spawn(command, dir, log)?;
    let result = pid_path
        .map(|path| write_beside(path, child.id().to_string().as_bytes()))
        .transpose()
        .and_then(|_| wait_within(&mut child, timeout).map_err(Error::task_internal));
    if let Ok(Some(status)) = result {
        return Ok(status_code(status));
    }
    if !end_tree(&mut child) {
        crate::task::warn(
            warn,
            "warning: could not signal the verify process group; killing the child process only",
        );
        child.kill().map_err(Error::task_internal)?;
    }
    child.wait().map_err(Error::task_internal)?;
    result.map(|_| TIMEOUT_EXIT)
}

fn wait_within(child: &mut Child, limit: Duration) -> std::io::Result<Option<ExitStatus>> {
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        if started.elapsed() >= limit {
            return Ok(None);
        }
        sleep(POLL);
    }
}

#[cfg(unix)]
fn spawn(command: &str, dir: &Path, log: File) -> Result<Child, Error> {
    use std::os::unix::process::CommandExt;
    let log_err = log.try_clone().map_err(Error::task_internal)?;
    Command::new("sh")
        .arg("-c")
        .arg(command)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(log_err)
        // A group of its own: children join it unless they move to another, and a group signal reaches every member.
        .process_group(0)
        .spawn()
        .map_err(Error::task_internal)
}

#[cfg(unix)]
pub(super) fn end_tree(child: &mut Child) -> bool {
    let pgid = child.id();
    let exited = signal_group("TERM", pgid).unwrap_or(false)
        && matches!(wait_within(child, KILL_GRACE), Ok(Some(_)));
    signal_group("KILL", pgid).unwrap_or(false) || exited || matches!(child.try_wait(), Ok(Some(_)))
}

#[cfg(unix)]
pub(super) fn group_alive(pgid: u32) -> Result<bool, Error> {
    signal_group("0", pgid).map_err(Error::task_internal)
}

#[cfg(unix)]
fn signal_group(signal: &str, pgid: u32) -> std::io::Result<bool> {
    Command::new("/bin/kill")
        .args(group_signal_args(signal, pgid))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
}

#[cfg(unix)]
fn status_code(status: ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    status
        .code()
        .or_else(|| status.signal().map(|signal| SIGNAL_EXIT_BASE + signal))
        .unwrap_or(1)
}

#[cfg(windows)]
fn spawn(command: &str, dir: &Path, log: File) -> Result<Child, Error> {
    use std::os::windows::process::CommandExt;
    let tail = command_tail(command)?;
    let log_err = log.try_clone().map_err(Error::task_internal)?;
    // With `/S /C`, cmd drops the first and the last quote of the rest of the line and runs what is between as typed.
    Command::new("cmd")
        .args(["/D", "/S", "/C"])
        .raw_arg(tail)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(log_err)
        .spawn()
        .map_err(Error::task_internal)
}

#[cfg(windows)]
pub(super) fn end_tree(child: &mut Child) -> bool {
    // `/T` also ends every process whose parent id leads back to the pid; without `/F` taskkill only asks a window to close.
    let delivered = Command::new("taskkill")
        .args(tree_kill_args(child.id()))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    delivered || matches!(child.try_wait(), Ok(Some(_)))
}

#[cfg(windows)]
fn status_code(status: ExitStatus) -> i32 {
    status.code().unwrap_or(1)
}

#[cfg(any(unix, test))]
fn group_signal_args(signal: &str, pgid: u32) -> [String; 3] {
    [format!("-{signal}"), "--".to_owned(), format!("-{pgid}")]
}

#[cfg(any(windows, test))]
fn command_tail(command: &str) -> Result<String, Error> {
    let command = command.trim_end_matches(['\r', '\n']);
    // `cmd /C` stops reading at the first line break and drops the rest without an error.
    if command.contains(['\r', '\n']) {
        return Err(Error::TaskUsage(
            "the verify command spans more than one line, and cmd would run only the first; join the lines with `&&`"
                .to_owned(),
        ));
    }
    Ok(format!("\"{command}\""))
}

#[cfg(any(windows, test))]
fn tree_kill_args(pid: u32) -> [String; 4] {
    [
        "/T".to_owned(),
        "/F".to_owned(),
        "/PID".to_owned(),
        pid.to_string(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_unix_group_signal_names_the_negative_group_id() {
        assert_eq!(group_signal_args("TERM", 4321), ["-TERM", "--", "-4321"]);
    }

    #[test]
    fn the_windows_command_tail_wraps_the_command_in_one_pair_of_quotes() {
        assert_eq!(
            command_tail(r#"echo "a b" && exit 3"#).unwrap(),
            r#""echo "a b" && exit 3""#
        );
    }

    #[test]
    fn the_windows_command_tail_trims_line_breaks_at_the_end() {
        assert_eq!(command_tail("exit 3\n").unwrap(), r#""exit 3""#);
        assert_eq!(command_tail("exit 3\r\n").unwrap(), r#""exit 3""#);
    }

    #[test]
    fn the_windows_command_tail_refuses_a_line_break_inside_the_command() {
        for command in [
            "echo one\nexit 3",
            "echo one\r\nexit 3",
            "echo one\rexit 3",
            "\nexit 3",
        ] {
            let refused = command_tail(command);
            assert!(
                matches!(&refused, Err(Error::TaskUsage(message)) if message.contains("more than one line")),
                "{command:?}: {refused:?}"
            );
        }
    }

    #[test]
    fn the_windows_tree_kill_names_the_pid_with_tree_and_force() {
        assert_eq!(tree_kill_args(4321), ["/T", "/F", "/PID", "4321"]);
    }

    #[test]
    fn run_returns_the_status_and_logs_both_streams() {
        let dir = tempfile::tempdir().unwrap();
        let log_path = dir.path().join("log");
        let log = File::create(&log_path).unwrap();
        let mut warned = Vec::new();
        let code = run(
            "echo out && echo err 1>&2 && exit 3",
            dir.path(),
            log,
            Duration::from_secs(30),
            &mut warned,
        )
        .unwrap();
        assert_eq!(code, 3);
        let text = std::fs::read_to_string(&log_path).unwrap();
        assert!(text.contains("out") && text.contains("err"), "{text}");
        assert!(warned.is_empty());
    }

    #[test]
    fn tracked_records_the_verify_process_and_stops_on_a_failed_pid_write() {
        let dir = tempfile::tempdir().unwrap();
        let pid = dir.path().join("runner.pid");
        let run = |command: &str, path: &Path| {
            tracked(
                command,
                dir.path(),
                File::create(dir.path().join("log")).unwrap(),
                Duration::from_secs(30),
                &mut Vec::new(),
                Some(path),
            )
        };
        assert_eq!(run("exit 7", &pid).unwrap(), 7);
        assert!(
            std::fs::read_to_string(&pid)
                .unwrap()
                .parse::<u32>()
                .unwrap()
                > 1
        );
        let wait = if cfg!(windows) {
            "ping -n 6 127.0.0.1 > NUL"
        } else {
            "sleep 5"
        };
        let started = Instant::now();
        assert!(run(wait, dir.path()).is_err());
        assert!(started.elapsed() < Duration::from_secs(4));
    }

    #[test]
    fn run_ends_a_command_that_outlives_its_timeout() {
        let dir = tempfile::tempdir().unwrap();
        let log = File::create(dir.path().join("log")).unwrap();
        let wait = if cfg!(windows) {
            "ping -n 6 127.0.0.1 > NUL"
        } else {
            "sleep 5"
        };
        let mut warned = Vec::new();
        let started = std::time::Instant::now();
        let code = run(wait, dir.path(), log, Duration::from_secs(1), &mut warned).unwrap();
        assert_eq!(code, 124);
        assert!(started.elapsed() < Duration::from_secs(4));
        assert!(warned.is_empty(), "{}", String::from_utf8_lossy(&warned));
    }
}
