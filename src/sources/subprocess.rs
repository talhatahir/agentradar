//! Running an outside program with a time limit, for the adapters that have
//! to start one (`agents` and `ports`).
//!
//! Only the dashboard's worker thread, `doctor`, `bench` and the one-shot
//! outputs call this, so the screen never waits on a program.

use std::ffi::OsStr;
use std::io::Read;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// How a program that ran ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finished {
    /// The exit code, or `None` when a signal ended it.
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl Finished {
    pub fn success(&self) -> bool {
        self.code == Some(0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunError {
    /// No such program.
    NotFound,
    /// The program could not be started, or waited for, for another reason.
    Spawn(String),
    /// It did not finish in time and was killed.
    TimedOut,
}

/// Run `program` with `args`, standard input closed, and return what it
/// printed. A program still running at `timeout` is killed.
pub fn run(program: &OsStr, args: &[&str], timeout: Duration) -> Result<Finished, RunError> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => RunError::NotFound,
            _ => RunError::Spawn(e.to_string()),
        })?;

    // Drain both pipes on their own threads so a chatty child can never block
    // on a full pipe while we wait for it.
    let stdout = drain(child.stdout.take());
    let stderr = drain(child.stderr.take());

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(RunError::TimedOut);
            }
            Ok(None) => thread::sleep(Duration::from_millis(10)),
            Err(e) => return Err(RunError::Spawn(e.to_string())),
        }
    };

    Ok(Finished {
        code: status.code(),
        stdout: stdout.join().unwrap_or_default(),
        stderr: stderr.join().unwrap_or_default(),
    })
}

fn drain<R: Read + Send + 'static>(pipe: Option<R>) -> thread::JoinHandle<String> {
    thread::spawn(move || {
        let mut text = String::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_string(&mut text);
        }
        text
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_program_is_not_found() {
        let outcome = run(
            OsStr::new("/nonexistent/agentradar-test-program"),
            &[],
            Duration::from_secs(1),
        );
        assert_eq!(outcome, Err(RunError::NotFound));
    }

    #[test]
    fn exit_code_and_output_are_returned() {
        let finished = run(
            OsStr::new("/bin/sh"),
            &["-c", "echo out; echo err >&2; exit 3"],
            Duration::from_secs(5),
        )
        .expect("sh runs");
        assert_eq!(finished.code, Some(3));
        assert!(!finished.success());
        assert_eq!(finished.stdout, "out\n");
        assert_eq!(finished.stderr, "err\n");
    }

    #[test]
    fn a_slow_program_is_killed() {
        let started = Instant::now();
        let outcome = run(
            OsStr::new("/bin/sh"),
            &["-c", "sleep 5"],
            Duration::from_millis(100),
        );
        assert_eq!(outcome, Err(RunError::TimedOut));
        assert!(started.elapsed() < Duration::from_secs(4));
    }
}
