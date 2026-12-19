//! The end-to-end harness: the Fly mock, the registry and a standalone family
//! app, started from their built binaries on free local ports, plus the
//! Flutter app in Chrome through `flutter drive`.
//!
//! [`Stack::start`] starts the services and waits for each `/healthz`.
//! [`drive`] serves the app on the stack's web origin and runs an integration
//! test in Chrome. Dropping either stops everything it started, also when a
//! test panics. Linux only: it uses process groups, the `kill` command and
//! `/proc`.
//!
//! [`Timings`] names durations, logs them and checks them against
//! [`BOOT_CEILING`]. The stack records each service's startup time, and a
//! [`Recorder`] between the registry and the Fly mock times each Fly API
//! call.
//!
//! [`Stack::start_family_app`] starts another family app on a data directory
//! that already exists, such as the volume directory the Fly mock made for an
//! account, which [`only_volume_dir`] finds.

mod drive;
mod process;
mod recorder;
mod timing;

use std::ffi::OsString;
use std::fmt;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub use drive::{Drive, DriveOutcome, DriveResult, drive};
pub use process::live_processes_in_group;
use process::{Group, Groups, TICK};
pub use recorder::{Call, Recorder, fly_call_name, fly_call_timings};
pub use timing::{BOOT_CEILING, TIMING_PREFIX, Timing, Timings};

/// The default time each service has to answer `/healthz`.
pub const HEALTH_TIMEOUT: Duration = Duration::from_secs(20);

/// The default time children get to exit after SIGTERM before SIGKILL.
pub const STOP_GRACE: Duration = Duration::from_secs(5);

/// A program to run, with its arguments.
#[derive(Clone, Debug)]
pub struct Program {
    pub path: PathBuf,
    pub args: Vec<OsString>,
}

impl Program {
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            args: Vec::new(),
        }
    }

    #[must_use]
    pub fn arg(mut self, arg: impl Into<OsString>) -> Self {
        self.args.push(arg.into());
        self
    }
}

/// The three service programs.
#[derive(Clone, Debug)]
pub struct Binaries {
    pub fly_mock: Program,
    pub registry: Program,
    pub family_app: Program,
}

impl Binaries {
    /// `fly-mock`, `registry` and `family-app` in `dir`.
    #[must_use]
    pub fn in_dir(dir: &Path) -> Self {
        Self {
            fly_mock: Program::new(dir.join("fly-mock")),
            registry: Program::new(dir.join("registry")),
            family_app: Program::new(dir.join("family-app")),
        }
    }

    /// The binaries Cargo built next to the running test, such as
    /// `target/debug`. Build them first; see `e2e/README.md`.
    #[must_use]
    pub fn built() -> Self {
        Self::in_dir(&built_dir())
    }
}

/// The profile directory of the running test executable, which Cargo puts in
/// its `deps` directory.
fn built_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| {
            let dir = exe.parent()?;
            // Out of `deps`, if it is there.
            let dir = dir
                .parent()
                .filter(|_| dir.ends_with("deps"))
                .unwrap_or(dir);
            Some(dir.to_path_buf())
        })
        .unwrap_or(Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/debug"))
}

/// How to start the stack.
#[derive(Clone, Debug)]
pub struct Options {
    pub binaries: Binaries,
    /// How long each service has to answer `/healthz`.
    pub health_timeout: Duration,
    /// How long children get to exit after SIGTERM before SIGKILL.
    pub stop_grace: Duration,
    /// `REGISTRY_ALLOWED_ORIGINS` for the registry, if not the web origin.
    /// For negative tests only.
    pub registry_allowed_origins: Option<String>,
    /// `FAMILY_APP_ALLOWED_ORIGINS` for the Fly mock and the standalone
    /// family app, if not the web origin. For negative tests only.
    pub family_app_allowed_origins: Option<String>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            binaries: Binaries::built(),
            health_timeout: HEALTH_TIMEOUT,
            stop_grace: STOP_GRACE,
            registry_allowed_origins: None,
            family_app_allowed_origins: None,
        }
    }
}

/// The running services. Dropping it stops them, then removes the run's
/// directory.
pub struct Stack {
    fly_mock_url: String,
    fly_api_url: String,
    registry_url: String,
    family_app_url: String,
    machine_port: u16,
    web_port: u16,
    web_origin: String,
    family_app_origins: String,
    family_app_program: Program,
    fly_mock_data: PathBuf,
    health_timeout: Duration,
    stop_grace: Duration,
    startup: Timings,
    // Declared before `fly_api` and `run_dir`, so the services stop before
    // the recorder and their data go.
    groups: Groups,
    fly_api: Recorder,
    run_dir: RunDir,
}

impl Stack {
    /// Starts the Fly mock, then the registry, then the standalone family
    /// app, each on a free port, and waits for each to answer `/healthz`.
    ///
    /// # Errors
    ///
    /// A message naming the service, if its binary is missing or can't
    /// start, it exits early, or it is not healthy within the time limit.
    /// Anything already started is stopped first.
    pub fn start(options: &Options) -> Result<Self, String> {
        let bins = &options.binaries;
        for (name, program) in [
            ("fly-mock", &bins.fly_mock),
            ("registry", &bins.registry),
            ("family-app", &bins.family_app),
        ] {
            if !program.path.is_file() {
                return Err(format!(
                    "{name}: no binary at {}; build it first, see e2e/README.md",
                    program.path.display()
                ));
            }
        }

        let web_port = free_port()?;
        let web_origin = format!("http://localhost:{web_port}");
        let registry_origins = options
            .registry_allowed_origins
            .clone()
            .unwrap_or_else(|| web_origin.clone());
        let family_app_origins = options
            .family_app_allowed_origins
            .clone()
            .unwrap_or_else(|| web_origin.clone());
        let machine_port = free_port()?;
        let run_dir = RunDir::create()?;
        let fly_mock_data = run_dir.subdir("fly-mock-data")?;
        let family_app_data = run_dir.subdir("family-app-data")?;
        let mut groups = Groups::new(options.stop_grace);
        let mut start = Starter {
            timeout: options.health_timeout,
            startup: Timings::new(),
        };

        let fly_mock_addr = local_addr(free_port()?);
        let mut fly_mock = command(&bins.fly_mock);
        fly_mock
            .env("FLY_MOCK_ADDR", fly_mock_addr.to_string())
            .env("FLY_MOCK_FAMILY_APP_BIN", &bins.family_app.path)
            .env("FLY_MOCK_DATA_DIR", &fly_mock_data)
            .env("FLY_MOCK_MACHINE_PORT", machine_port.to_string())
            .env("FAMILY_APP_ALLOWED_ORIGINS", &family_app_origins);
        let fly_mock_url = start.service(&mut groups, "fly-mock", &mut fly_mock, fly_mock_addr)?;
        // The registry calls the Fly mock through the recorder.
        let fly_api = Recorder::start(fly_mock_addr)?;
        let fly_api_url = fly_api.url();

        let registry_addr = local_addr(free_port()?);
        let mut registry = command(&bins.registry);
        registry
            .env("REGISTRY_ADDR", registry_addr.to_string())
            .env("REGISTRY_DB_PATH", run_dir.path.join("registry.db"))
            .env("FLY_API_HOSTNAME", &fly_api_url)
            .env_remove("FLY_API_TOKEN")
            .env("REGISTRY_FAMILY_APP_PORT", machine_port.to_string())
            .env("REGISTRY_ALLOWED_ORIGINS", &registry_origins);
        let registry_url = start.service(&mut groups, "registry", &mut registry, registry_addr)?;

        let family_app_addr = local_addr(free_port()?);
        let mut family_app = command(&bins.family_app);
        family_app
            .env("FAMILY_APP_ADDR", family_app_addr.to_string())
            .env("FAMILY_APP_DATA_DIR", &family_app_data)
            .env("FAMILY_APP_ALLOWED_ORIGINS", &family_app_origins);
        let family_app_url =
            start.service(&mut groups, "family-app", &mut family_app, family_app_addr)?;

        Ok(Self {
            fly_mock_url,
            fly_api_url,
            registry_url,
            family_app_url,
            machine_port,
            web_port,
            web_origin,
            family_app_origins,
            family_app_program: bins.family_app.clone(),
            fly_mock_data,
            health_timeout: options.health_timeout,
            stop_grace: options.stop_grace,
            startup: start.startup,
            groups,
            fly_api,
            run_dir,
        })
    }

    /// The Fly mock's base URL, such as `http://127.0.0.1:41234`.
    #[must_use]
    pub fn fly_mock_url(&self) -> &str {
        &self.fly_mock_url
    }

    /// The base URL the registry sends Fly API calls to: the [`Recorder`]
    /// in front of the Fly mock.
    #[must_use]
    pub fn fly_api_url(&self) -> &str {
        &self.fly_api_url
    }

    /// Every Fly API call the registry has completed so far, in order.
    #[must_use]
    pub fn fly_api_calls(&self) -> Vec<Call> {
        self.fly_api.calls()
    }

    /// How long each service took from spawn to its first `200` on
    /// `/healthz`, named `startup.fly-mock`, `startup.registry` and
    /// `startup.family-app`. The family app starts on a fresh data
    /// directory, so its time includes opening the database and migrating.
    #[must_use]
    pub fn startup_timings(&self) -> &Timings {
        &self.startup
    }

    /// The registry's base URL.
    #[must_use]
    pub fn registry_url(&self) -> &str {
        &self.registry_url
    }

    /// The standalone family app's base URL.
    #[must_use]
    pub fn family_app_url(&self) -> &str {
        &self.family_app_url
    }

    /// The port of every family app the Fly mock starts, which the registry
    /// puts in each account's address.
    #[must_use]
    pub fn machine_port(&self) -> u16 {
        self.machine_port
    }

    /// The free port chosen for serving the Flutter app.
    #[must_use]
    pub fn web_port(&self) -> u16 {
        self.web_port
    }

    /// The origin the Flutter app is served from, such as
    /// `http://localhost:41236`. The registry and the family apps allow it,
    /// unless [`Options`] says otherwise.
    #[must_use]
    pub fn web_origin(&self) -> &str {
        &self.web_origin
    }

    /// The process groups of the services: the Fly mock's holds the family
    /// apps it started. After the stack is dropped, none has a live process.
    #[must_use]
    pub fn process_groups(&self) -> Vec<u32> {
        self.groups.ids()
    }

    /// The Fly mock's data root, `FLY_MOCK_DATA_DIR`: it holds one directory
    /// per volume, named after the volume.
    #[must_use]
    pub fn fly_mock_data_dir(&self) -> &Path {
        &self.fly_mock_data
    }

    /// Starts another family app, from the same program as the stack's, on
    /// `data_dir`, on a free port on 127.0.0.1, and waits for its `/healthz`.
    /// It is one of the stack's process groups, so it stops when the stack is
    /// dropped. Returns its base URL and the time from spawn to its first
    /// `200` on `/healthz`.
    ///
    /// The directory must exist: the family app never creates it. The other
    /// family apps already on it keep running.
    ///
    /// # Errors
    ///
    /// A message naming the restarted family app, if it can't start, exits
    /// early, or is not healthy within the stack's health time limit.
    pub fn start_family_app(&mut self, data_dir: &Path) -> Result<(String, Duration), String> {
        let addr = local_addr(free_port()?);
        let mut family_app = command(&self.family_app_program);
        family_app
            .env("FAMILY_APP_ADDR", addr.to_string())
            .env("FAMILY_APP_DATA_DIR", data_dir)
            .env("FAMILY_APP_ALLOWED_ORIGINS", &self.family_app_origins);
        let spawned = Instant::now();
        let group = self
            .groups
            .push(Group::spawn(RESTARTED_FAMILY_APP, &mut family_app)?);
        wait_healthy(group, addr, self.health_timeout)?;
        Ok((format!("http://{addr}"), spawned.elapsed()))
    }

    /// This run's directory, which holds the services' data.
    #[must_use]
    pub fn run_dir(&self) -> &Path {
        &self.run_dir.path
    }

    pub(crate) fn stop_grace(&self) -> Duration {
        self.stop_grace
    }
}

/// The name of a family app started by [`Stack::start_family_app`], in its
/// failure messages.
const RESTARTED_FAMILY_APP: &str = "family-app (restart)";

/// The one directory in `root`, such as the volume directory under the Fly
/// mock's data root once one account has booted. Files are left out.
///
/// # Errors
///
/// A message naming `root`, if it can't be read or does not hold exactly
/// one directory.
pub fn only_volume_dir(root: &Path) -> Result<PathBuf, String> {
    let reading = format!("reading the volume root {}", root.display());
    let entries = context(std::fs::read_dir(root), &reading)?;
    let mut dirs = Vec::new();
    for entry in entries {
        let entry = context(entry, &reading)?;
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            dirs.push(entry.path());
        }
    }
    match <[PathBuf; 1]>::try_from(dirs) {
        Ok([dir]) => Ok(dir),
        Err(dirs) => Err(format!(
            "expected exactly one volume directory in {}, found {}",
            root.display(),
            dirs.len()
        )),
    }
}

pub(crate) fn command(program: &Program) -> Command {
    let mut command = Command::new(&program.path);
    command.args(&program.args);
    command
}

struct Starter {
    timeout: Duration,
    startup: Timings,
}

impl Starter {
    /// Starts one service and waits for its `/healthz`. The group is added to
    /// `groups` before waiting, so it is stopped on any failure.
    fn service(
        &mut self,
        groups: &mut Groups,
        name: &'static str,
        command: &mut Command,
        addr: SocketAddr,
    ) -> Result<String, String> {
        let spawned = Instant::now();
        let group = groups.push(Group::spawn(name, command)?);
        wait_healthy(group, addr, self.timeout)?;
        self.startup
            .record(format!("startup.{name}"), spawned.elapsed());
        Ok(format!("http://{addr}"))
    }
}

/// Waits for `GET /healthz` at `addr` to answer `200`.
fn wait_healthy(group: &mut Group, addr: SocketAddr, timeout: Duration) -> Result<(), String> {
    let name = group.name();
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = group.exited() {
            return Err(format!("{name}: exited before it was healthy ({status})"));
        }
        if healthy(addr) {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "{name}: did not answer GET http://{addr}/healthz with 200 within {:.1}s",
                timeout.as_secs_f32()
            ));
        }
        sleep(TICK);
    }
}

/// Whether `GET /healthz` at `addr` answers `200`.
pub(crate) fn healthy(addr: SocketAddr) -> bool {
    status_line(addr, "/healthz").is_some_and(|line| line.split(' ').nth(1) == Some("200"))
}

/// The status line of a `GET` to `path` at `addr`, read with short time
/// limits.
fn status_line(addr: SocketAddr, path: &str) -> Option<String> {
    let limit = Duration::from_millis(500);
    let mut stream = TcpStream::connect_timeout(&addr, limit).ok()?;
    stream.set_read_timeout(Some(limit)).ok()?;
    stream.set_write_timeout(Some(limit)).ok()?;
    let request = format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).ok()?;
    // Up to the first line end, the end of the stream or 256 bytes.
    let mut buf = Vec::new();
    BufReader::new(stream)
        .take(256)
        .read_until(b'\n', &mut buf)
        .ok()?;
    let text = String::from_utf8_lossy(&buf);
    Some(text.lines().next()?.to_owned())
}

/// A port the OS reports free on 127.0.0.1, released for a child to bind.
pub(crate) fn free_port() -> Result<u16, String> {
    let addr = TcpListener::bind("127.0.0.1:0").and_then(|listener| listener.local_addr());
    context(addr, "finding a free port").map(|addr| addr.port())
}

/// `result`, with its error as text after `what`, such as
/// `finding a free port: <error>`.
pub(crate) fn context<T>(
    result: Result<T, impl fmt::Display>,
    what: impl fmt::Display,
) -> Result<T, String> {
    result.map_err(|err| format!("{what}: {err}"))
}

fn local_addr(port: u16) -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], port))
}

/// A fresh directory for one run, removed on drop.
struct RunDir {
    path: PathBuf,
}

impl RunDir {
    fn create() -> Result<Self, String> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("e2e-{}-{n}-{nanos}", std::process::id()));
        let what = format!("creating the run directory {}", path.display());
        context(std::fs::create_dir(&path), what)?;
        Ok(Self { path })
    }

    fn subdir(&self, name: &str) -> Result<PathBuf, String> {
        let path = self.path.join(name);
        let what = format!("creating {}", path.display());
        context(std::fs::create_dir(&path), what)?;
        Ok(path)
    }
}

impl Drop for RunDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}
