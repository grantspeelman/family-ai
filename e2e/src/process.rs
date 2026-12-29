//! Child processes, each the leader of its own process group, so stopping one
//! also stops what it started: the family apps the Fly mock starts, and the
//! Chrome that chromedriver starts.

use std::fs;
use std::io::Read;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use std::os::unix::process::CommandExt;

/// The pause between checks while waiting for something.
pub(crate) const TICK: Duration = Duration::from_millis(25);

/// How long to wait for a group to vanish after SIGKILL.
const AFTER_KILL: Duration = Duration::from_secs(2);

/// A started child, the leader of its own process group.
pub(crate) struct Group {
    name: &'static str,
    child: Child,
}

impl Group {
    /// Starts `command` in a new process group. The error names the service.
    pub(crate) fn spawn(name: &'static str, command: &mut Command) -> Result<Self, String> {
        let program = command.get_program().to_owned();
        let child = command
            .stdin(Stdio::null())
            .process_group(0)
            .spawn()
            .map_err(|err| format!("{name}: could not start {}: {err}", program.display()))?;
        Ok(Self { name, child })
    }

    pub(crate) fn name(&self) -> &'static str {
        self.name
    }

    /// The process group id, which is the leader's pid.
    pub(crate) fn id(&self) -> u32 {
        self.child.id()
    }

    /// The leader's piped stdout and stderr, if any.
    pub(crate) fn take_output(&mut self) -> Vec<Box<dyn Read + Send>> {
        let mut pipes: Vec<Box<dyn Read + Send>> = Vec::new();
        if let Some(out) = self.child.stdout.take() {
            pipes.push(Box::new(out));
        }
        if let Some(err) = self.child.stderr.take() {
            pipes.push(Box::new(err));
        }
        pipes
    }

    /// The leader's exit status, if it has exited.
    pub(crate) fn exited(&mut self) -> Option<ExitStatus> {
        self.child.try_wait().ok().flatten()
    }
}

/// Started groups, stopped together on drop, also when a test panics.
pub(crate) struct Groups {
    groups: Vec<Group>,
    grace: Duration,
}

impl Groups {
    pub(crate) fn new(grace: Duration) -> Self {
        Self {
            groups: Vec::new(),
            grace,
        }
    }

    /// Adds `group` and gives it back for waiting on.
    pub(crate) fn push(&mut self, group: Group) -> &mut Group {
        self.groups.push(group);
        self.groups.last_mut().expect("just pushed")
    }

    pub(crate) fn ids(&self) -> Vec<u32> {
        self.groups.iter().map(Group::id).collect()
    }

    /// Sends every group SIGTERM, waits up to the grace period for all of them
    /// to exit, sends SIGKILL to any group with a process still running, and
    /// reaps the leaders.
    pub(crate) fn stop(&mut self) {
        if self.groups.is_empty() {
            return;
        }
        for group in &self.groups {
            signal("TERM", group.id());
        }
        if !self.wait_until_gone(self.grace) {
            for group in &mut self.groups {
                if !live_processes_in_group(group.id()).is_empty() {
                    eprintln!(
                        "e2e: {} did not stop on SIGTERM, sending SIGKILL",
                        group.name
                    );
                    signal("KILL", group.id());
                }
            }
            self.wait_until_gone(AFTER_KILL);
        }
        for mut group in self.groups.drain(..) {
            let _ = group.child.kill();
            let _ = group.child.wait();
        }
    }

    /// Reaps exited leaders until no group has a live process, or `limit`
    /// passes. True if every group is gone.
    fn wait_until_gone(&mut self, limit: Duration) -> bool {
        let deadline = Instant::now() + limit;
        loop {
            let mut gone = true;
            for group in &mut self.groups {
                let _ = group.child.try_wait();
                gone &= live_processes_in_group(group.id()).is_empty();
            }
            if gone {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            sleep(TICK);
        }
    }
}

impl Drop for Groups {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Sends `signal` to every process in group `pgid`, through the `kill`
/// command. A group that is already gone is not an error.
fn signal(signal: &str, pgid: u32) {
    let _ = Command::new("kill")
        .args(["-s", signal, "--", &format!("-{pgid}")])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// The pids of processes in group `pgid` that are still running: zombies,
/// which have exited and only wait to be reaped, are left out. Reads `/proc`,
/// so Linux only.
#[must_use]
pub fn live_processes_in_group(pgid: u32) -> Vec<u32> {
    // No `/proc` means no processes to find.
    fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse::<u32>().ok())
        .filter(|pid| {
            fs::read_to_string(format!("/proc/{pid}/stat"))
                .ok()
                .and_then(|stat| running_in_group(&stat))
                == Some(pgid)
        })
        .collect()
}

/// The process group from a `/proc/<pid>/stat` line, or None for a zombie or
/// dead process. The fields after the command name, which ends at the last
/// `)`, are state, parent pid and process group.
fn running_in_group(stat: &str) -> Option<u32> {
    let rest = &stat[stat.rfind(')')? + 1..];
    let mut fields = rest.split_whitespace();
    let state = fields.next()?;
    if state == "Z" || state == "X" {
        return None;
    }
    fields.nth(1)?.parse().ok()
}
