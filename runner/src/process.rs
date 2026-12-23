//! Child processes under a deadline and a cancellation flag, with output streamed to the redactor.
use std::io::{Read, Write};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

use crate::redact::Redactor;

const TICK: Duration = Duration::from_millis(25);
/// Delay between SIGTERM and SIGKILL, and maximum wait for output after exit.
const GRACE: Duration = Duration::from_secs(5);

/// Job log shared with reader threads. Output arriving after `finish` is dropped.
#[derive(Clone)]
pub struct Log(Arc<Mutex<Option<Redactor>>>);

impl Log {
    pub fn new(redactor: Redactor) -> Self {
        Self(Arc::new(Mutex::new(Some(redactor))))
    }

    pub fn write(&self, bytes: &[u8]) {
        let mut log = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(redactor) = log.as_mut() {
            redactor.push(bytes);
        }
    }

    pub fn note(&self, message: &str) {
        self.write(format!("gfct-runner: {message}\n").as_bytes());
    }

    pub fn finish(&self) -> String {
        let mut log = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        log.take().map(Redactor::finish).unwrap_or_default()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Exited(i32),
    TimedOut,
    Cancelled,
}

fn signal_group(child: &Child, signal: i32) {
    if let Ok(pid) = i32::try_from(child.id()) {
        // SAFETY: plain syscall. The child leads its own process group (see `run`).
        unsafe { libc::killpg(pid, signal) };
    }
}

fn wait_until(child: &mut Child, deadline: Instant) -> std::io::Result<Option<ExitStatus>> {
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        if Instant::now() >= deadline {
            return Ok(None);
        }
        std::thread::sleep(TICK);
    }
}

/// Runs `command` in its own process group with stdout and stderr merged into `log`.
/// The whole group is dead when this returns.
pub fn run(
    mut command: Command,
    input: Option<Zeroizing<Vec<u8>>>,
    log: &Log,
    deadline: Instant,
    cancel: &AtomicBool,
) -> std::io::Result<Outcome> {
    let (mut reader, writer) = std::io::pipe()?;
    command
        .process_group(0)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(writer.try_clone()?)
        .stderr(writer);
    let mut child = command.spawn()?;
    // The command still owns the write ends: without this the reader would never see the end.
    drop(command);

    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        std::thread::spawn(move || {
            // A child that exits early closes the pipe: its status tells the story.
            let _ = stdin.write_all(&input);
        });
    }
    let (done, drained) = mpsc::channel();
    let sink = log.clone();
    std::thread::spawn(move || {
        let mut chunk = Zeroizing::new(vec![0u8; 65_536]);
        // Keeps reading after the log is full, so a verbose job never gets SIGPIPE.
        loop {
            match reader.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => sink.write(&chunk[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        let _ = done.send(());
    });

    let outcome = loop {
        if let Some(status) = child.try_wait()? {
            let code = status
                .code()
                .unwrap_or_else(|| 128 + status.signal().unwrap_or(0));
            break Outcome::Exited(code);
        }
        let stop = if cancel.load(Ordering::Relaxed) {
            Outcome::Cancelled
        } else if Instant::now() >= deadline {
            Outcome::TimedOut
        } else {
            std::thread::sleep(TICK);
            continue;
        };
        signal_group(&child, libc::SIGTERM);
        if wait_until(&mut child, Instant::now() + GRACE)?.is_none() {
            signal_group(&child, libc::SIGKILL);
            child.wait()?;
        }
        break stop;
    };
    // Background processes left behind by the job.
    signal_group(&child, libc::SIGKILL);
    // A process that escaped the group may still hold the pipe: do not wait for it forever.
    let _ = drained.recv_timeout(GRACE);
    Ok(outcome)
}
