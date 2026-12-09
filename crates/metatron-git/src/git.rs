use std::{
    io::Read,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use crate::{Error, Unknown};

const MAX_STDOUT: u64 = 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) fn git(root: &Path, args: &[&str]) -> Result<Vec<u8>, Error> {
    let mut child = Command::new("/usr/bin/git")
        .current_dir(root)
        .env_clear()
        .envs([
            ("LC_ALL", "C"),
            ("GIT_CONFIG_NOSYSTEM", "1"),
            ("GIT_CONFIG_GLOBAL", "/dev/null"),
            ("GIT_ATTR_NOSYSTEM", "1"),
            ("GIT_TERMINAL_PROMPT", "0"),
        ])
        .args([
            "--no-pager",
            "--no-optional-locks",
            "--no-replace-objects",
            "--no-lazy-fetch",
            "-c",
            "protocol.allow=never",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.untrackedCache=false",
            "-c",
            "core.attributesFile=/dev/null",
            "-c",
            "core.filemode=true",
            "-c",
            "core.symlinks=true",
            "-c",
            "core.ignorecase=false",
        ])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| Unknown("cannot execute fixed local Git"))?;

    let stdout = child.stdout.take().expect("piped Git stdout");
    let mut stderr = child.stderr.take().expect("piped Git stderr");
    // Drain concurrently so neither pipe can stall Git. Dropping the reader
    // closes its pipe on overflow rather than draining unbounded data.
    thread::scope(|scope| {
        let out = scope.spawn(move || {
            let mut bytes = Vec::new();
            stdout.take(MAX_STDOUT + 1).read_to_end(&mut bytes).ok()?;
            (bytes.len() as u64 <= MAX_STDOUT).then_some(bytes)
        });
        let err = scope.spawn(move || stderr.read(&mut [0]).ok() == Some(0));
        let deadline = Instant::now() + TIMEOUT;
        let result = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status.success(),
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(5)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break false;
                }
            }
        };
        let bytes = out
            .join()
            .map_err(|_| Unknown("Git stdout reader failed"))?;
        let quiet = err
            .join()
            .map_err(|_| Unknown("Git stderr reader failed"))?;
        match bytes {
            Some(bytes) if result && quiet => Ok(bytes),
            _ => Err(Unknown(
                "Git failed, warned, or exceeded an inspection bound",
            )),
        }
    })
}

// Owner repositories can still have settings that hide paths or run helpers.
// Only admit the common local configuration needed by ordinary worktrees.
pub(crate) fn check_config(root: &Path) -> Result<(), Error> {
    let output = git(
        root,
        &[
            "config",
            "--local",
            "--no-includes",
            "--null",
            "--name-only",
            "--list",
        ],
    )?;
    for key in records(&output)? {
        match text(key)? {
            "core.repositoryformatversion"
            | "core.filemode"
            | "core.bare"
            | "core.logallrefupdates"
            | "core.symlinks"
            | "core.ignorecase"
            | "core.excludesfile"
            | "extensions.objectformat"
            | "extensions.refstorage"
            | "user.name"
            | "user.email" => {}
            key if key.starts_with("remote.")
                && [".url", ".pushurl", ".fetch"]
                    .iter()
                    .any(|suffix| key.ends_with(suffix)) => {}
            key if key.starts_with("branch.")
                && [".remote", ".merge"]
                    .iter()
                    .any(|suffix| key.ends_with(suffix)) => {}
            _ => return Err(Unknown("unsupported local Git configuration")),
        }
    }
    Ok(())
}

pub(crate) fn records(output: &[u8]) -> Result<impl Iterator<Item = &[u8]>, Error> {
    let bytes = if output.is_empty() {
        output
    } else {
        output
            .strip_suffix(b"\0")
            .ok_or(Unknown("incomplete NUL-delimited Git output"))?
    };
    Ok(bytes
        .split(|b| *b == 0)
        .take(if output.is_empty() { 0 } else { usize::MAX }))
}

pub(crate) fn line(output: &[u8]) -> Result<&str, Error> {
    let line = output
        .strip_suffix(b"\n")
        .filter(|line| !line.contains(&b'\n'))
        .ok_or(Unknown("expected one complete Git output line"))?;
    text(line)
}

pub(crate) fn text(bytes: &[u8]) -> Result<&str, Error> {
    std::str::from_utf8(bytes).map_err(|_| Unknown("non-UTF-8 Git evidence"))
}
