// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Test program that acts as the Remote. It starts the driver, sets it up with a real receiver
//! and runs the checks over the WebSocket. Some checks ask the owner on the terminal. The volume
//! is never set above the limit in `checks::MAX_VOLUME`. The names in [`AVOID_FILE`] are always
//! added to `--avoid-sources`.
//!
//! Before the driver starts, it is built with [`build_args`], unless `--no-build` or `--driver`
//! is given. The build uses the dev profile, or the release profile with `--release`.
//!
//! Usage: `remote-sim <receiver address> [--driver <path>] [--only a,b] [--skip a,b]
//! [--kinds a,b] [--avoid-sources a,b] [--host-name <name>] [--no-power] [--no-oracle]
//! [--http] [--no-build] [--release] [--port <port>] [--commands <path>]`

// All texts go through `say` or `out`: a print to a closed terminal panics.
#![deny(clippy::print_stdout, clippy::print_stderr)]

mod checks;
mod driver;
mod guard;
mod oracle;
mod restore;
/// The list of the driver: the texts that change a speaker setting.
#[path = "../../../src/speaker_text.rs"]
mod speaker_text;
mod subwoofer;
mod ws;

use driver::Driver;
use std::fmt::{self, Display};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use ws::Client;

/// All steps in the order of [`run`].
const STEPS: [&str; 49] = [
    "metadata",
    "setup",
    "entities",
    "states",
    "position_sends",
    "values",
    "signal",
    "heos",
    "media_keys",
    "media_info",
    "remote_ui",
    "standby",
    "remote_wake",
    "quick_wake",
    "unused_receiver",
    "selects",
    "remote_commands",
    "standby_run",
    "suspended_wake",
    "dirac_power_probe",
    "mute",
    "source",
    "sound_mode",
    "volume",
    "power",
    "abort_setup",
    "setup_off",
    "http_mode",
    "configure_options",
    "volume_step",
    "hold",
    "probe_again",
    "backup_restore",
    "unreachable",
    "config_file",
    "address_lookup",
    "driver_restart",
    "start_commands",
    "debug_log",
    "python_config",
    "broken_config",
    "select_sweep",
    "extra_entities",
    "sound_number_steps",
    "settings_restore",
    "simple_commands",
    "receiver_restart",
    "restore_power",
    "log",
];
/// Steps that set up the driver and connect it. The other checks need them.
const BASE_STEPS: [&str; 3] = ["setup", "entities", "states"];
/// Steps at the end that set the power and the mute state back to the start, lower the volume to
/// the start volume (not above -40 dB, only with the second connection) if it is higher, and check
/// the driver log. They always run, also after a stop with a signal, see [`run`].
const END_STEPS: [&str; 2] = ["restore_power", "log"];
/// Steps that run only if `--only` names them.
const OPT_IN_STEPS: [&str; 6] = [
    "dirac_power_probe",
    "hold",
    "receiver_restart",
    "setup_off",
    "standby_run",
    "start_commands",
];

/// A step in [`END_STEPS`] always runs. Else `--skip` wins. Without `--only`, all steps except
/// [`OPT_IN_STEPS`] run. With `--only`, the named steps and [`BASE_STEPS`] run.
fn selected(only: &[String], skip: &[String], name: &str) -> bool {
    if END_STEPS.contains(&name) {
        return true;
    }
    if skip.iter().any(|n| n == name) {
        return false;
    }
    if only.is_empty() {
        !OPT_IN_STEPS.contains(&name)
    } else {
        BASE_STEPS.contains(&name) || only.iter().any(|n| n == name)
    }
}

/// If the step `name` runs. After a stop of the checks with a signal (`stopped`), only the
/// [`END_STEPS`] run. Else [`selected`] tells.
fn runs(only: &[String], skip: &[String], stopped: bool, name: &str) -> bool {
    if stopped {
        END_STEPS.contains(&name)
    } else {
        selected(only, skip, name)
    }
}

/// The repository folder. Results and the restore file go there, whatever the current folder is.
pub fn repo_root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("tools/remote-sim is in the repository")
}

/// Local file with sources that the checks never select, in the folder of this tool. Git ignores
/// it, so it can hold real source names. Names are separated by commas or new lines. Each whole
/// entry must be part of a name or the telnet name of the source, so the file has no comments.
pub const AVOID_FILE: &str = "avoid-sources.txt";

/// The names in [`AVOID_FILE`]. A missing file gives no names.
fn read_avoid_file(path: &Path) -> Result<Vec<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(avoid_names(&text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// Names separated by commas or new lines. A byte order mark and spaces around a name are removed,
/// and empty names are left out.
fn avoid_names(text: &str) -> Vec<String> {
    text.trim_start_matches('\u{feff}')
        .split([',', '\n'])
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Arguments of `cargo` that build the driver in the repository folder: the dev profile, or the
/// release profile with `release`.
const fn build_args(release: bool) -> &'static [&'static str] {
    if release {
        &["build", "--release", "--locked"]
    } else {
        &["build", "--locked"]
    }
}

/// Argument of `cargo` that writes the build messages as JSON lines to stdout. The diagnostics and
/// the progress go to stderr as text.
const MESSAGE_ARG: &str = "--message-format=json-render-diagnostics";

/// Name of the driver binary.
const BIN_NAME: &str = "uc-intg-denonmarantz";

/// Build the driver with [`build_args`] and return the path of the binary that cargo gives. It
/// is in the target folder of cargo, for example from `CARGO_TARGET_DIR`. The diagnostics and the
/// progress of cargo go to the terminal.
async fn build_driver(release: bool) -> Result<PathBuf, String> {
    let manifest = repo_root().join("Cargo.toml");
    let build_args = build_args(release);
    out(format_args!(
        "Building the driver: cargo {} --manifest-path {}",
        build_args.join(" "),
        manifest.display()
    ));
    let build = tokio::task::spawn_blocking(move || -> std::io::Result<_> {
        use std::io::BufRead;
        let mut child = std::process::Command::new("cargo")
            .args(build_args)
            .arg(MESSAGE_ARG)
            .arg("--manifest-path")
            .arg(&manifest)
            .current_dir(repo_root())
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .spawn()?;
        let mut bin = None;
        if let Some(stdout) = child.stdout.take() {
            // All output is read, so cargo never waits on a full pipe. Bytes that are not UTF-8
            // become U+FFFD.
            for line in std::io::BufReader::new(stdout).split(b'\n') {
                let line = match line {
                    Ok(line) => line,
                    Err(e) => {
                        // Without the output, the build result is not known: stop cargo.
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(e);
                    }
                };
                if let Some(path) = artifact_executable(&String::from_utf8_lossy(&line)) {
                    bin = Some(path);
                }
            }
        }
        Ok((child.wait()?, bin))
    });
    let (status, bin) = build
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r.map_err(|e| e.to_string()))
        .map_err(|e| format!("cannot run cargo to build the driver: {e}. Use --no-build to start the driver as it is"))?;
    if !status.success() {
        return Err(format!(
            "the driver build failed ({status}). Fix the build, or use --no-build to start the driver as it is"
        ));
    }
    bin.ok_or_else(|| {
        format!("cargo did not name the {BIN_NAME} binary. Use --driver <path> to start it")
    })
}

/// The path of the driver binary in a JSON message of cargo. `None` for other messages.
fn artifact_executable(line: &str) -> Option<PathBuf> {
    // Most messages have no binary: they are not parsed.
    if !line.contains("\"executable\":\"") {
        return None;
    }
    let message: serde_json::Value = serde_json::from_str(line).ok()?;
    let is_bin = message["reason"] == "compiler-artifact"
        && message["target"]["name"] == BIN_NAME
        && message["target"]["kind"]
            .as_array()
            .is_some_and(|kinds| kinds.iter().any(|k| k == "bin"));
    is_bin
        .then(|| message["executable"].as_str().map(PathBuf::from))
        .flatten()
}

/// A failed or skipped check.
pub struct Fail {
    pub msg: String,
    pub skip: bool,
}

impl Fail {
    pub fn new(msg: impl Into<String>) -> Self {
        Self {
            msg: msg.into(),
            skip: false,
        }
    }

    pub fn skip(msg: impl Into<String>) -> Self {
        Self {
            msg: msg.into(),
            skip: true,
        }
    }
}

impl<E: std::error::Error> From<E> for Fail {
    fn from(e: E) -> Self {
        Self::new(e.to_string())
    }
}

impl Display for Fail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.msg)
    }
}

/// Result of a check: a note for the report.
pub type Check = Result<String, Fail>;

/// Where the driver binary comes from.
#[derive(Debug, PartialEq, Eq)]
pub enum Build {
    /// Built with [`build_args`] before the start.
    Cargo,
    /// `--no-build`: [`repo_bin`] as it is.
    Repo,
    /// `--driver <path>`: that binary as it is. It wins over `--no-build` and `--release`.
    Custom(PathBuf),
}

/// The binary of the driver in the target folder of the repository: of the dev profile, or of
/// the release profile with `release`.
fn repo_bin(release: bool) -> PathBuf {
    let profile = if release { "release" } else { "debug" };
    repo_root().join("target").join(profile).join(BIN_NAME)
}

pub struct Options {
    pub address: String,
    /// Where the driver binary comes from.
    pub build: Build,
    /// `--release`: the build and `--no-build` use the release profile, not the dev profile.
    pub release: bool,
    pub only: Vec<String>,
    pub skip: Vec<String>,
    pub no_power: bool,
    /// No second connection to the receiver: the values are not compared with it. The set back of
    /// the restore file at the start still connects to the receiver.
    pub no_oracle: bool,
    pub port: u16,
    pub commands: PathBuf,
    /// Selects for the sweep. Empty: all.
    pub kinds: Vec<String>,
    /// Sources that the checks never select: a source whose telnet name or any name contains one
    /// of these, without case. Also filled from [`AVOID_FILE`]. Empty: the checks select no source
    /// at all.
    pub avoid_sources: Vec<String>,
    /// Host name of the receiver for the `address_lookup` check. `None`: that part is skipped.
    pub host_name: Option<String>,
    /// `--http`: after the first setup, switch the driver to HTTP mode (no telnet) for the other
    /// steps.
    pub http: bool,
}

impl Options {
    /// A source that the checks may select. Without sources to avoid, none: a source must never be
    /// selected by mistake.
    pub fn may_select(&self, source: &str) -> bool {
        if self.avoid_sources.is_empty() {
            return false;
        }
        let source = source.to_lowercase();
        !self
            .avoid_sources
            .iter()
            .any(|a| source.contains(&a.to_lowercase()))
    }
}

/// Mute and volume of the receiver at the start of the run.
pub struct Start {
    pub muted: Option<bool>,
    pub volume: Option<f64>,
}

pub struct Ctx {
    pub opt: Options,
    pub client: Client,
    pub driver: Driver,
    /// A second connection to the receiver, for the values that it has.
    pub oracle: Option<oracle::Oracle>,
    /// Device key: the MAC address or serial number of the receiver.
    pub key: String,
    /// The receiver counts as on at the start. If the second connection knows the power of the
    /// main zone in the `states` step: the main zone was on. Else: true for every start state of
    /// the media player but `OFF`. True before the `states` step.
    pub was_on: bool,
    /// Mute and volume at the start of the run, as read by the `states` step. `None` before that
    /// step.
    pub start: Option<Start>,
    /// The driver shows the tuner entities: the setup option, else the stored `has_tuner`.
    pub tuner: bool,
    /// Questions to the owner in the current step and the answers, for the report.
    pub answers: Vec<String>,
    /// Lines of the terminal, from [`checks::stdin_lines`].
    pub stdin: Option<tokio::sync::mpsc::UnboundedReceiver<String>>,
    /// The rises of the receiver volume in the current step.
    pub rises: checks::Rises,
    /// The device key and the configuration file after the base steps, for [`checks::after_stop`].
    /// `None` before that.
    pub good: Option<checks::Good>,
    /// The results file.
    results: PathBuf,
    /// The step that runs, and its start.
    running: Option<(&'static str, Instant)>,
    /// The first signal, if it came while the steps ran, see [`run`].
    first: Option<First>,
    report: Vec<String>,
    failed: usize,
    skipped: usize,
}

impl Ctx {
    pub fn mp(&self) -> String {
        format!("media_player.{}", self.key)
    }

    pub fn remote(&self) -> String {
        format!("remote.{}", self.key)
    }

    pub fn select(&self, kind: &str) -> String {
        format!("select.{kind}.{}", self.key)
    }

    pub fn sensor(&self, kind: &str) -> String {
        format!("sensor.{kind}.{}", self.key)
    }

    /// Connect a new Remote, like a Remote that wakes up. Like the core, it subscribes the
    /// entities before `connect`: the driver connects only receivers with subscribed entities.
    pub async fn reconnect(&mut self) -> Result<(), Fail> {
        self.client = Client::connect(self.driver.port).await?;
        let data = self
            .client
            .request_ok("get_available_entities", serde_json::Value::Null)
            .await?;
        let ids: Vec<&str> = data["available_entities"]
            .as_array()
            .map_or_default(|a| a.iter().filter_map(|e| e["entity_id"].as_str()).collect());
        self.client
            .request_ok("subscribe_events", serde_json::json!({ "entity_ids": ids }))
            .await?;
        self.client.send_event("connect").await
    }

    fn runs(&self, name: &str) -> bool {
        runs(
            &self.opt.only,
            &self.opt.skip,
            self.stopped().is_some(),
            name,
        )
    }

    /// Run a check and print the result. Returns false for a failure.
    async fn step(
        &mut self,
        name: &'static str,
        check: impl AsyncFnOnce(&mut Self) -> Check,
    ) -> bool {
        if !self.runs(name) {
            return true;
        }
        let start = Instant::now();
        self.running = Some((name, start));
        self.rises = checks::Rises::default();
        let mut result = check(self).await;
        self.running = None;
        let ms = start.elapsed().as_millis();
        // A rise is a failure, also when a later error or a skip left it out of the result.
        let (msg, failed) = match &result {
            Ok(note) => (note.as_str(), false),
            Err(f) => (f.msg.as_str(), !f.skip),
        };
        if let Some(msg) = self.rises.missing(msg) {
            result = Err(Fail::new(msg));
        } else if !failed && !self.rises.texts.is_empty() {
            result = Err(Fail::new(msg.to_owned()));
        }
        let (tag, note) = match result {
            Ok(note) => ("PASS", note),
            Err(f) if f.skip => {
                self.skipped += 1;
                ("SKIP", checks::stop_text_once(f.msg))
            }
            Err(f) => {
                self.failed += 1;
                ("FAIL", checks::stop_text_once(f.msg))
            }
        };
        let line = if note.is_empty() {
            format!("{tag}  {name} ({ms} ms)")
        } else {
            format!("{tag}  {name} ({ms} ms): {note}")
        };
        self.finish_line(line);
        tag != "FAIL"
    }

    /// Add the owner answers of the current step to `line`, show the line and add it to the
    /// report. The answers are then empty for the next step.
    fn finish_line(&mut self, mut line: String) {
        if !self.answers.is_empty() {
            line.push_str(" [owner: ");
            line.push_str(&self.answers.join("; "));
            line.push(']');
            self.answers.clear();
        }
        out(&line);
        self.report.push(line);
    }

    /// Mark the checks as stopped by the signal `stop`, so that only the [`END_STEPS`] run from
    /// here on. Returns the step that was running and the time it ran.
    fn stop(&mut self, stop: Stop) -> Option<(&'static str, Duration)> {
        self.first = Some(First::Stopped(stop));
        self.take_running()
    }

    /// The signal that stopped the checks.
    const fn stopped(&self) -> Option<Stop> {
        match self.first {
            Some(First::Stopped(stop)) => Some(stop),
            Some(First::Noted(_)) | None => None,
        }
    }

    /// The step that runs and the time it ran. The step counts as not running after this.
    fn take_running(&mut self) -> Option<(&'static str, Duration)> {
        self.running
            .take()
            .map(|(name, start)| (name, start.elapsed()))
    }

    /// Add the `STOP` line for the step `running` of [`Ctx::stop`], which the signal `stop`
    /// stopped. `ready` is the result of [`checks::after_stop`]. A stopped step with a noted rise
    /// counts as failed.
    fn stop_line(
        &mut self,
        running: Option<(&'static str, Duration)>,
        stop: Stop,
        ready: Result<(), Fail>,
    ) {
        let ready = ready.as_ref().err().map(|e| e.msg.as_str());
        let (line, failed) = stop_text(running, stop, ready, &self.rises);
        if failed {
            self.failed += 1;
        }
        self.finish_line(line);
    }
}

/// The `STOP` line for the step `running` of [`Ctx::stop`], which the signal `stop` stopped,
/// without the answers of the owner, and true if the stopped step counts as failed. `ready` is
/// the error of [`checks::after_stop`]. `rises` are the rises that the stopped step noted, see
/// [`push_rises`]. Without a stopped step they are from a step that ended, whose result holds
/// them.
fn stop_text(
    running: Option<(&str, Duration)>,
    stop: Stop,
    ready: Option<&str>,
    rises: &checks::Rises,
) -> (String, bool) {
    let stop = stop.name();
    let mut line = match running {
        Some((name, ran)) => format!(
            "STOP  {name} ({} ms): stopped by {stop}. {STOP_LEFT}",
            ran.as_millis()
        ),
        None => format!("STOP  stopped by {stop} between two steps"),
    };
    if let Some(msg) = ready {
        line.push_str(". The driver is not ready for the end steps: ");
        line.push_str(msg);
    }
    let failed = running.is_some() && push_rises(&mut line, rises);
    (line, failed)
}

/// The `STOP` line for the step `name`, which ran for `ran`, when the signal `stop` ends the
/// tool at once, without the answers of the owner, and true if the step counts as failed.
/// `first`: this signal stopped the step before, and `stop` came before the end steps. The end
/// steps do not run to their end, so the line does not have [`STOP_LEFT`]. `rises` are the rises
/// that the step noted, see [`push_rises`].
fn hard_stop_text(
    name: &str,
    ran: Duration,
    stop: Stop,
    first: Option<Stop>,
    rises: &checks::Rises,
) -> (String, bool) {
    let ms = ran.as_millis();
    let stop = stop.name();
    let mut line = match first {
        Some(first) => format!(
            "STOP  {name} ({ms} ms): stopped by {}, then {stop} came before the end steps",
            first.name()
        ),
        None => format!("STOP  {name} ({ms} ms): stopped by {stop}"),
    };
    let failed = push_rises(&mut line, rises);
    (line, failed)
}

/// Add the volume failures in `rises` to the `STOP` line `line`, with the stop text after a rise
/// that was not lowered. True if there is one: the stopped step then counts as failed.
fn push_rises(line: &mut String, rises: &checks::Rises) -> bool {
    let Some(text) = rises.missing("") else {
        return false;
    };
    line.push_str(". FAIL, volume failures of this step: ");
    line.push_str(&text);
    true
}

/// What the end steps do not set back after a stop in the middle of a step.
const STOP_LEFT: &str = "The end steps set back only the power, the mute state and a higher \
    volume. Check by hand what this step changes, for example the source or a sound setting";

/// The text after the first stop signal while the base or middle steps run. The name of the
/// signal comes before it.
const STOP_TEXT: &str = "the checks stop. The end steps restore_power and log still run, with a \
    new start of the driver. A second signal that is not SIGHUP, for example Ctrl-C, ends the tool \
    at once";

/// The text after a first stop signal that comes while the end steps run. The name of the signal
/// comes before it.
const NOTED_STOP_TEXT: &str = "the end steps run to their end, then the tool ends. A second \
    signal that is not SIGHUP, for example Ctrl-C, ends the tool at once";

/// The text after a second stop signal, which ends the tool while [`checks::after_stop`] or the
/// end steps run. The name of the signal comes before it.
const HARD_STOP_TEXT: &str = "the tool ends at once. The receiver may not be set back: check the \
    power, the mute state and the volume by hand. The results file has the checks until now and \
    is not complete";

/// The text after a stop signal between the first start of the driver and the first check.
const EARLY_STOP_TEXT: &str = "the tool ends before the first check";

/// The text for the first SIGHUP that does not count, see [`Stops`].
const HANGUP_LEFT_OUT_TEXT: &str = "SIGHUP: ignored, it came after another signal";

/// The end of the summary after a stop signal that came after the last step. The name of the
/// signal comes before it.
const LATE_STOP_TEXT: &str = " after the last step";

/// The part of the summary after a first stop signal that came while the end steps ran. The name
/// of the signal comes before it.
const NOTED_SUMMARY_TEXT: &str = " while the end steps ran";

/// A signal that stops the tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(
    not(unix),
    allow(dead_code, reason = "only the unix signals make all variants")
)]
enum Stop {
    /// Ctrl-C on the terminal (SIGINT).
    CtrlC,
    /// SIGTERM.
    Terminate,
    /// SIGHUP, for example when the terminal closes.
    Hangup,
    /// SIGQUIT, for example Ctrl-\ on the terminal.
    Quit,
}

impl Stop {
    /// Exit code of a run that this signal stopped: 128 plus the signal number.
    const fn exit_code(self) -> i32 {
        match self {
            Self::CtrlC => 130,
            Self::Terminate => 143,
            Self::Hangup => 129,
            Self::Quit => 131,
        }
    }

    /// Name of the signal in the texts.
    const fn name(self) -> &'static str {
        match self {
            Self::CtrlC => "Ctrl-C",
            Self::Terminate => "SIGTERM",
            Self::Hangup => "SIGHUP",
            Self::Quit => "SIGQUIT",
        }
    }
}

/// The first signal of a run, if it came while the steps ran and did not end the tool at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum First {
    /// This signal stopped the checks.
    Stopped(Stop),
    /// This signal came while the end steps ran. It stopped no step.
    Noted(Stop),
}

impl First {
    /// The signal.
    const fn stop(self) -> Stop {
        match self {
            Self::Stopped(stop) | Self::Noted(stop) => stop,
        }
    }
}

/// The stop signals of the process. `main` makes one before the first start of the driver and
/// uses it until the process ends, so each signal ends with a stopped driver. One task listens
/// from [`Stops::listen`] on, so a signal between two waits is kept.
///
/// A SIGHUP counts only as the first signal. After another signal (also a SIGHUP) it is left
/// out, so it never ends the tool at once: a terminal that closes must not end the end steps,
/// which set the receiver back.
struct Stops {
    signals: tokio::sync::mpsc::UnboundedReceiver<Stop>,
    /// A signal came.
    seen: bool,
    /// A SIGHUP was left out, and [`HANGUP_LEFT_OUT_TEXT`] was shown.
    left_out: bool,
}

impl Stops {
    /// Start to listen. On unix, SIGINT, SIGTERM, SIGHUP and SIGQUIT are taken when this
    /// returns: from then on they do not end the process by themselves. On other systems only
    /// Ctrl-C is taken, at the first run of the task, which is at the next wait of the caller.
    /// On unix, a signal that cannot be taken keeps its default action, and a line on stderr
    /// says so.
    fn listen() -> Self {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        #[cfg(unix)]
        {
            use tokio::signal::unix::{Signal, SignalKind, signal};
            let take = |kind, stop: Stop| {
                signal(kind)
                    .inspect_err(|e| say(format_args!("cannot listen for {}: {e}", stop.name())))
                    .ok()
            };
            // The next signal of `signal`. `None` if the signal was not taken.
            async fn recv(signal: &mut Option<Signal>) -> Option<()> {
                signal.as_mut()?.recv().await
            }
            let mut interrupt = take(SignalKind::interrupt(), Stop::CtrlC);
            let mut terminate = take(SignalKind::terminate(), Stop::Terminate);
            let mut quit = take(SignalKind::quit(), Stop::Quit);
            let mut hangup = take(SignalKind::hangup(), Stop::Hangup);
            tokio::spawn(async move {
                loop {
                    // SIGHUP is last: if it waits together with another signal, the other
                    // signal is sent first, so the SIGHUP does not count as the first signal.
                    let stop = tokio::select! {
                        biased;
                        Some(()) = recv(&mut interrupt) => Stop::CtrlC,
                        Some(()) = recv(&mut terminate) => Stop::Terminate,
                        Some(()) = recv(&mut quit) => Stop::Quit,
                        Some(()) = recv(&mut hangup) => Stop::Hangup,
                        else => break,
                    };
                    if tx.send(stop).is_err() {
                        break;
                    }
                }
            });
        }
        #[cfg(not(unix))]
        tokio::spawn(async move {
            while tokio::signal::ctrl_c().await.is_ok() && tx.send(Stop::CtrlC).is_ok() {}
        });
        Self::new(rx)
    }

    /// The stop signals that come out of `signals`.
    const fn new(signals: tokio::sync::mpsc::UnboundedReceiver<Stop>) -> Self {
        Self {
            signals,
            seen: false,
            left_out: false,
        }
    }

    /// True if `stop` counts: each signal but a SIGHUP that comes after another signal. The
    /// first SIGHUP that is left out gets a line on stderr.
    fn counts(&mut self, stop: Stop) -> bool {
        if !std::mem::replace(&mut self.seen, true) || stop != Stop::Hangup {
            return true;
        }
        if !std::mem::replace(&mut self.left_out, true) {
            say(HANGUP_LEFT_OUT_TEXT);
        }
        false
    }

    /// Wait for the next signal that counts. Never ends if no signal can be read.
    async fn next(&mut self) -> Stop {
        loop {
            match self.signals.recv().await {
                Some(stop) if self.counts(stop) => return stop,
                Some(_) => {}
                None => return std::future::pending().await,
            }
        }
    }

    /// A signal that waits and counts, if there is one. It takes that signal.
    fn try_next(&mut self) -> Option<Stop> {
        loop {
            let stop = self.signals.try_recv().ok()?;
            if self.counts(stop) {
                return Some(stop);
            }
        }
    }
}

/// The result of `work`, or the stop signal that came before `work` ended. `work` is dropped
/// where it waits when a signal comes. A signal that waits wins over `work`.
async fn until_stop<T>(stops: &mut Stops, work: impl Future<Output = T>) -> Result<T, Stop> {
    tokio::select! {
        biased;
        stop = stops.next() => Err(stop),
        done = work => Ok(done),
    }
}

/// Run `work`, the end steps, and return its result, or the signal that ends the tool at once.
/// `work` is then dropped where it waits. `first` is the first signal until here. With one,
/// each signal ends the tool. Else the first signal does not stop `work`: [`NOTED_STOP_TEXT`] is
/// shown and the signal is kept as [`First::Noted`], and only a second signal ends the tool.
/// The second value is the first signal of the run, as known when this returns. A SIGHUP after
/// another signal does not come out of `stops`, so it never ends the tool.
async fn to_end<T>(
    stops: &mut Stops,
    mut first: Option<First>,
    work: impl Future<Output = T>,
) -> (Result<T, Stop>, Option<First>) {
    let mut work = std::pin::pin!(work);
    loop {
        match until_stop(stops, work.as_mut()).await {
            Ok(done) => return (Ok(done), first),
            Err(stop) if first.is_some() => return (Err(stop), first),
            Err(stop) => {
                say(format_args!("\n{}: {NOTED_STOP_TEXT}", stop.name()));
                first = Some(First::Noted(stop));
            }
        }
    }
}

/// Write `text` as a line to stderr. An error is ignored: after SIGHUP the terminal can be gone,
/// and `eprintln` would panic. All texts of the tool use this or [`out`], so a closed terminal or
/// pipe cannot end the tool before the end steps ran and the driver is stopped.
pub fn say(text: impl Display) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr(), "{text}");
}

/// Write `text` as a line to stdout. An error is ignored, as in [`say`]: `println` would panic.
pub fn out(text: impl Display) {
    use std::io::Write;
    let _ = writeln!(std::io::stdout(), "{text}");
}

/// End the process at once after the signal `stop`, with `text` on stderr. The driver is stopped
/// first: the exit runs no drop.
async fn end_now(driver: &mut Driver, stop: Stop, text: &str) -> ! {
    say(format_args!("\n{}: {text}", stop.name()));
    driver.stop().await;
    std::process::exit(stop.exit_code());
}

/// End the process at once after the signal `stop` while [`checks::after_stop`] or the end steps
/// run. `stop` is a second signal and never a SIGHUP, see [`Stops`]. The driver is stopped first:
/// the exit runs no drop. Then the results file is written with the report until now, a `STOP`
/// line from [`hard_stop_text`] (with the owner answers of the step, also shown on the terminal),
/// and a summary that says that the run is not complete. The `STOP` line is for `cut`, the step
/// that the first signal stopped, or else for the step that runs. A failed write does not stop
/// the exit.
async fn hard_stop(ctx: &mut Ctx, stop: Stop, cut: Option<(&'static str, Duration)>) -> ! {
    say(format_args!("\n{}: {HARD_STOP_TEXT}", stop.name()));
    ctx.driver.stop().await;
    let running = ctx.take_running();
    if let Some((name, ran)) = cut.or(running) {
        let first = ctx.stopped().filter(|_| cut.is_some());
        let (line, failed) = hard_stop_text(name, ran, stop, first, &ctx.rises);
        if failed {
            ctx.failed += 1;
        }
        ctx.finish_line(line);
    }
    let summary = summary_text(ctx.failed, ctx.skipped, ctx.first, End::Hard(stop));
    show_results(&ctx.results, &ctx.report, &summary);
    std::process::exit(stop.exit_code());
}

/// How a run ended, for [`summary_text`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End {
    /// All steps ran, or the end steps ran after a stop with a signal or with a signal that
    /// came while they ran.
    Complete,
    /// All steps ran, and this signal came after the last step.
    Late(Stop),
    /// This signal ended the tool at once while [`checks::after_stop`] or the end steps ran.
    Hard(Stop),
}

/// The start of the summary after a signal that ended the tool at once.
const NOT_COMPLETE: &str = "NOT COMPLETE: the run was ended at once by ";

/// The summary line of a run. `first`: the first signal, if it came while the steps ran and did
/// not end the tool at once.
fn summary_text(failed: usize, skipped: usize, first: Option<First>, end: End) -> String {
    use fmt::Write;
    let mut summary = String::new();
    if let End::Hard(stop) = end {
        summary.push_str(NOT_COMPLETE);
        summary.push_str(stop.name());
        summary.push_str(", the receiver may not be set back. Until then: ");
    }
    let _ = write!(summary, "{failed} checks failed, {skipped} skipped");
    match first {
        Some(First::Stopped(stop)) => {
            summary.push_str(", stopped by ");
            summary.push_str(stop.name());
        }
        Some(First::Noted(stop)) => {
            summary.push_str(", ");
            summary.push_str(stop.name());
            summary.push_str(NOTED_SUMMARY_TEXT);
        }
        None => {}
    }
    if let End::Late(stop) = end {
        summary.push_str(", ");
        summary.push_str(stop.name());
        summary.push_str(LATE_STOP_TEXT);
    }
    summary
}

/// The text of the results file: the report lines, an empty line and the summary.
fn results_text(report: &[String], summary: &str) -> String {
    let len = report.iter().map(|line| line.len() + 1).sum::<usize>() + summary.len() + 2;
    let mut text = String::with_capacity(len);
    for line in report {
        text.push_str(line);
        text.push('\n');
    }
    text.push('\n');
    text.push_str(summary);
    text.push('\n');
    text
}

/// Write the results file `file` with [`results_text`]. Its folder is made if it is missing.
fn write_results(file: &Path, report: &[String], summary: &str) -> std::io::Result<()> {
    file.parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(file, results_text(report, summary)))
}

/// Write the results file `file` with [`write_results`], then show the summary and the path of
/// the file, or the error of the write. Texts that cannot be shown are left out.
fn show_results(file: &Path, report: &[String], summary: &str) {
    let written = write_results(file, report, summary);
    out(format_args!("\n{summary}"));
    match written {
        Ok(()) => out(format_args!("Results: {}", file.display())),
        Err(e) => say(format_args!("cannot write {}: {e}", file.display())),
    }
}

fn parse() -> Result<Options, String> {
    parse_from(std::env::args().skip(1))
}

/// Parse the arguments without the program name.
fn parse_from(mut args: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut opt = Options {
        address: String::new(),
        build: Build::Cargo,
        release: false,
        only: Vec::new(),
        skip: Vec::new(),
        no_power: false,
        no_oracle: false,
        port: 19090,
        commands: repo_root().join("resources/commands.tsv"),
        kinds: Vec::new(),
        avoid_sources: Vec::new(),
        host_name: None,
        http: false,
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--driver" => {
                opt.build = Build::Custom(args.next().ok_or("--driver needs a path")?.into());
            }
            "--only" => opt.only.extend(step_list("--only", args.next())?),
            "--skip" => {
                let list = step_list("--skip", args.next())?;
                if let Some(base) = list.iter().find(|n| BASE_STEPS.contains(&n.as_str())) {
                    return Err(format!(
                        "--skip: {base} cannot be skipped, the other checks need it. Steps that cannot be skipped: {}",
                        BASE_STEPS.join(", ")
                    ));
                }
                opt.skip.extend(list);
            }
            "--commands" => opt.commands = args.next().ok_or("--commands needs a path")?.into(),
            "--kinds" => opt.kinds.extend(name_list("--kinds", args.next())?),
            "--avoid-sources" => {
                opt.avoid_sources
                    .extend(name_list("--avoid-sources", args.next())?);
            }
            "--host-name" => {
                let name = args.next().ok_or("--host-name needs a name")?;
                if name.is_empty() || name.starts_with('-') {
                    return Err(format!("--host-name needs a name, not {name:?}"));
                }
                opt.host_name = Some(name);
            }
            "--no-oracle" => opt.no_oracle = true,
            "--no-build" => {
                if opt.build == Build::Cargo {
                    opt.build = Build::Repo;
                }
            }
            "--release" => opt.release = true,
            "--no-power" => opt.no_power = true,
            "--http" => opt.http = true,
            "--port" => {
                opt.port = args
                    .next()
                    .and_then(|p| p.parse().ok())
                    .ok_or("--port needs a number")?;
            }
            other if other.starts_with('-') => return Err(format!("unknown option {other}")),
            other if !opt.address.is_empty() => {
                return Err(format!(
                    "more than one receiver address: {} and {other}",
                    opt.address
                ));
            }
            other => opt.address = other.to_owned(),
        }
    }
    if opt.address.is_empty() {
        return Err("the receiver address is missing".into());
    }
    Ok(opt)
}

/// A note if `--skip` names an end step: end steps are not skipped.
fn skip_note(skip: &[String]) -> Option<String> {
    skip.iter()
        .any(|n| END_STEPS.contains(&n.as_str()))
        .then(|| format!("{} always run", END_STEPS.join(" and ")))
}

/// Names of `--kinds` or `--avoid-sources`, separated by commas. Spaces around a name are removed
/// and empty names are left out. Refuses a missing value, a value that starts with `-` and a value
/// without names.
fn name_list(flag: &str, value: Option<String>) -> Result<Vec<String>, String> {
    let value = value.ok_or_else(|| format!("{flag} needs names"))?;
    if value.starts_with('-') {
        return Err(format!("{flag} needs names, not the option {value}"));
    }
    let names: Vec<String> = value
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect();
    if names.is_empty() {
        return Err(format!("{flag}: no names in {value:?}"));
    }
    Ok(names)
}

/// Step names of `--only` or `--skip`, separated by commas. Spaces around a name are removed.
/// Refuses a missing value and unknown or empty names.
fn step_list(flag: &str, value: Option<String>) -> Result<Vec<String>, String> {
    let value = value.ok_or_else(|| format!("{flag} needs step names"))?;
    value
        .split(',')
        .map(str::trim)
        .map(|name| {
            if STEPS.contains(&name) {
                Ok(name.to_owned())
            } else {
                Err(format!(
                    "{flag}: unknown step {name:?}. Steps: {}",
                    STEPS.join(", ")
                ))
            }
        })
        .collect()
}

/// Write the log of the tool, with the telnet queries and event codes of the second connection, to
/// `sim.log` in `dir`. Only if `RUST_LOG` is set and not empty; it selects what is logged.
fn start_log(dir: &Path) {
    if std::env::var_os("RUST_LOG").is_none_or(|v| v.is_empty()) {
        return;
    }
    let filter = match tracing_subscriber::EnvFilter::try_from_default_env() {
        Ok(filter) => filter,
        Err(e) => {
            say(format_args!("RUST_LOG not valid: {e}, no sim.log"));
            return;
        }
    };
    let path = dir.join("sim.log");
    match std::fs::File::create(&path) {
        Ok(file) => {
            tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_writer(std::sync::Mutex::new(file))
                .with_ansi(false)
                .init();
            out(format_args!("Log of the tool: {}", path.display()));
        }
        Err(e) => say(format_args!("cannot create {}: {e}", path.display())),
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let mut opt = match parse() {
        Ok(o) => o,
        Err(e) => {
            say(format_args!(
                "{e}\nUsage: remote-sim <receiver address> [--driver <path>] [--only a,b] [--skip a,b] [--kinds a,b] [--avoid-sources a,b] [--host-name <name>] [--no-power] [--no-oracle] [--http] [--no-build] [--release] [--port <port>] [--commands <path>]"
            ));
            std::process::exit(2);
        }
    };
    let avoid_file = Path::new(env!("CARGO_MANIFEST_DIR")).join(AVOID_FILE);
    match read_avoid_file(&avoid_file) {
        Ok(names) if names.is_empty() => {
            out(format_args!(
                "No sources to avoid in {}",
                avoid_file.display()
            ));
        }
        Ok(names) => {
            out(format_args!(
                "Sources to avoid from {}: {}",
                avoid_file.display(),
                names.len()
            ));
            opt.avoid_sources.extend(names);
        }
        Err(e) => early_exit(&e),
    }
    if let Some(note) = skip_note(&opt.skip) {
        out(note);
    }
    // A busy port stops the run before the build and before the receiver is contacted.
    if let Err(e) = driver::check_port_free(opt.port).await {
        early_exit(&e.msg);
    }
    // Before the receiver is contacted: a failed build or a missing binary stops the run.
    let bin = driver_bin(&opt.build, opt.release)
        .await
        .unwrap_or_else(|e| early_exit(&e));
    if opt.build != Build::Cargo
        && let Some(text) = old_driver(&bin, &opt.build)
    {
        out(text);
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let dir = std::env::temp_dir().join(format!("remote-sim-{stamp}"));
    if let Err(e) = tokio::fs::create_dir_all(&dir).await {
        early_exit(&format!("cannot create {}: {e}", dir.display()));
    }
    start_log(&dir);
    if let Some(note) = restore::after_early_stop(&opt).await {
        out(note);
    }
    // Before the first start of the driver, so each stop signal ends with a stopped driver.
    let mut stops = Stops::listen();
    let mut driver = Driver::new(&bin, &dir, opt.port);
    match until_stop(&mut stops, driver.start()).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => {
            // The exit runs no drop, so the driver is stopped here.
            driver.stop().await;
            say(e);
            std::process::exit(2);
        }
        Err(stop) => end_now(&mut driver, stop, EARLY_STOP_TEXT).await,
    }
    let client = match until_stop(&mut stops, Client::connect(opt.port)).await {
        Ok(Ok(c)) => c,
        Ok(Err(e)) => {
            // The exit runs no drop, so the driver is stopped here.
            driver.stop().await;
            say(e);
            std::process::exit(2);
        }
        Err(stop) => end_now(&mut driver, stop, EARLY_STOP_TEXT).await,
    };
    out(format_args!(
        "Driver log and configuration: {}",
        dir.display()
    ));
    let mut ctx = Ctx {
        opt,
        client,
        driver,
        oracle: None,
        key: String::new(),
        was_on: true,
        start: None,
        tuner: true,
        answers: Vec::new(),
        rises: checks::Rises::default(),
        good: None,
        results: repo_root()
            .join("test-results")
            .join(format!("remote-sim-results-{stamp}.md")),
        running: None,
        first: None,
        // Started at once on a terminal, so lines typed before a prompt are dropped. A run in the
        // background with a terminal stdin stops; use `< /dev/null` there.
        stdin: checks::terminal().then(checks::stdin_lines),
        report: Vec::new(),
        failed: 0,
        skipped: 0,
    };
    run(&mut ctx, &mut stops).await;
    // A stop signal from here on: the close of the second connection is not awaited, the driver
    // is still stopped and the results file is still written. The file is written before the
    // summary is shown.
    let mut late = None;
    if let Some(oracle) = &ctx.oracle {
        late = until_stop(&mut stops, oracle.close()).await.err();
    }
    ctx.driver.stop().await;
    // Let the signal task run, so a signal that it took but did not send yet is seen.
    tokio::task::yield_now().await;
    late = late.or_else(|| stops.try_next());
    let end = late.map_or(End::Complete, End::Late);
    let summary = summary_text(ctx.failed, ctx.skipped, ctx.first, end);
    show_results(&ctx.results, &ctx.report, &summary);
    // A signal while the results file is written is ignored.
    std::process::exit(exit_code(ctx.failed, ctx.first, late));
}

/// The exit code of a run that came to its end: the code of `late`, the signal that came after
/// the last step, else the code of `first`, the first signal, else 1 if a check failed.
fn exit_code(failed: usize, first: Option<First>, late: Option<Stop>) -> i32 {
    late.or_else(|| first.map(First::stop))
        .map_or_else(|| i32::from(failed > 0), Stop::exit_code)
}

/// Print `msg` and end with exit code 2. For a stop before the set back of the restore file: if
/// that file is there, a second line says that its settings are not set back.
fn early_exit(msg: &str) -> ! {
    say(msg);
    if restore::FILE.exists() {
        say(format_args!(
            "The settings of the last run are not set back. They are in {}",
            restore::FILE.display()
        ));
    }
    std::process::exit(2);
}

/// The driver binary for `build`. [`Build::Cargo`] builds it first. `release` chooses the
/// profile of [`Build::Cargo`] and of [`Build::Repo`].
async fn driver_bin(build: &Build, release: bool) -> Result<PathBuf, String> {
    match build {
        Build::Cargo => build_driver(release).await,
        Build::Repo => existing_repo_bin(repo_bin(release)),
        Build::Custom(bin) => existing_custom_bin(bin),
    }
}

/// `bin` for [`Build::Custom`], or an error if the file is missing.
fn existing_custom_bin(bin: &Path) -> Result<PathBuf, String> {
    if bin.is_file() {
        Ok(bin.to_path_buf())
    } else {
        Err(format!(
            "{} not found. Check the path of --driver",
            bin.display()
        ))
    }
}

/// `bin` for [`Build::Repo`], or an error if the file is missing.
fn existing_repo_bin(bin: PathBuf) -> Result<PathBuf, String> {
    if bin.is_file() {
        Ok(bin)
    } else {
        Err(format!(
            "{} not found. Build it or leave out --no-build, or use --driver <path>",
            bin.display()
        ))
    }
}

/// A warning if the driver binary is older than a file in `src` or `resources`, or than
/// `Cargo.toml`, `Cargo.lock` or `build.rs` of its repo. The repo is the folder above
/// `target/<profile>/` with a `Cargo.toml`. `None` if it is not older or not in a repo. For
/// [`Build::Repo`] the hint names the [`build_args`] of the profile and says to leave out
/// `--no-build`.
fn old_driver(bin: &Path, build: &Build) -> Option<String> {
    let built = std::fs::metadata(bin).ok()?.modified().ok()?;
    let profile = bin.parent()?.file_name()?.to_str()?;
    let root = bin.ancestors().nth(3)?;
    let root = if root.as_os_str().is_empty() {
        Path::new(".")
    } else {
        root
    };
    if !root.join("Cargo.toml").is_file() {
        return None;
    }
    let hint = match profile {
        _ if *build == Build::Repo => {
            let build_args = build_args(profile == "release").join(" ");
            format!("cargo {build_args} or leave out --no-build")
        }
        "debug" => "cargo build".to_owned(),
        "release" => "cargo build --release".to_owned(),
        other => format!("cargo build --profile {other}"),
    };
    let modified = |f: &str| std::fs::metadata(root.join(f)).ok()?.modified().ok();
    let newest = ["src", "resources"]
        .iter()
        .filter_map(|d| newest_file(&root.join(d)))
        .chain(
            ["Cargo.toml", "Cargo.lock", "build.rs"]
                .into_iter()
                .filter_map(modified),
        )
        .max()?;
    (newest > built).then(|| {
        format!(
            "WARNING: the driver binary {} may be older than the source: run {hint} \
             (ignore this if it has nothing to build)",
            bin.display()
        )
    })
}

/// Time of the newest file in `dir` and its subfolders.
fn newest_file(dir: &Path) -> Option<std::time::SystemTime> {
    let mut newest = None;
    for entry in std::fs::read_dir(dir).ok()?.filter_map(Result::ok) {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let time = if kind.is_dir() {
            newest_file(&entry.path())
        } else {
            entry.metadata().ok().and_then(|m| m.modified().ok())
        };
        newest = newest.max(time);
    }
    newest
}

/// Run the steps. The first stop signal (Ctrl-C and, on unix, SIGTERM, SIGHUP or SIGQUIT) stops
/// the base and middle steps: the step that runs is dropped where it waits,
/// [`checks::after_stop`] gets the driver ready, and the end steps still run. A second signal
/// that is not SIGHUP ends the process at once, see [`hard_stop`]; a SIGHUP after another signal
/// is left out, see [`Stops`]. A first signal that comes while the end steps run does not stop
/// them: it is kept in [`Ctx::first`] for the summary and the exit code, see [`to_end`].
async fn run(ctx: &mut Ctx, stops: &mut Stops) {
    if let Err(stop) = until_stop(stops, first_steps(ctx)).await {
        say(format_args!("\n{}: {STOP_TEXT}", stop.name()));
        let running = ctx.stop(stop);
        match until_stop(stops, checks::after_stop(ctx)).await {
            Ok(ready) => ctx.stop_line(running, stop, ready),
            Err(second) => hard_stop(ctx, second, running).await,
        }
    }
    let (done, first) = to_end(stops, ctx.first, end_steps(ctx)).await;
    ctx.first = first;
    if let Err(stop) = done {
        hard_stop(ctx, stop, None).await;
    }
}

/// The base steps and, if they pass, the middle steps.
async fn first_steps(ctx: &mut Ctx) {
    // A failed setup or connect makes the other checks fail, so only the end steps run then.
    if ctx.step("metadata", checks::metadata).await
        && ctx.step("setup", checks::setup_first).await
        && ctx.step("entities", checks::entities).await
        && ctx.step("states", checks::states).await
    {
        ctx.good = checks::Good::read(ctx).await;
        middle_steps(ctx).await;
    }
}

/// The steps of [`END_STEPS`].
async fn end_steps(ctx: &mut Ctx) {
    ctx.step("restore_power", checks::restore_power).await;
    ctx.step("log", checks::log).await;
}

/// The checks between the base steps and the end steps.
async fn middle_steps(ctx: &mut Ctx) {
    // Right after `states`: it counts the sends of the driver start.
    ctx.step("position_sends", checks::position_sends).await;
    ctx.step("values", checks::values).await;
    ctx.step("signal", checks::signal).await;
    ctx.step("heos", checks::heos).await;
    // Next to `heos`: both can ask the owner to start HEOS.
    ctx.step("media_keys", checks::media_keys).await;
    ctx.step("media_info", checks::media_info).await;
    ctx.step("remote_ui", checks::remote_ui).await;
    ctx.step("standby", checks::standby).await;
    ctx.step("remote_wake", checks::remote_wake).await;
    ctx.step("quick_wake", checks::quick_wake).await;
    ctx.step("unused_receiver", checks::unused_receiver).await;
    ctx.step("selects", checks::selects).await;
    ctx.step("remote_commands", checks::remote_commands).await;
    // Runs only with `--only standby_run`.
    ctx.step("standby_run", checks::standby_run).await;
    // Stops the driver process over a standby, like a Remote in standby.
    ctx.step("suspended_wake", checks::suspended_wake).await;
    // Runs only with `--only dirac_power_probe`.
    ctx.step("dirac_power_probe", checks::dirac_power_probe)
        .await;
    ctx.step("mute", checks::mute).await;
    ctx.step("source", checks::source).await;
    ctx.step("sound_mode", checks::sound_mode).await;
    ctx.step("volume", checks::volume).await;
    ctx.step("power", checks::power).await;
    ctx.step("abort_setup", checks::abort_setup).await;
    // Takes about 8 minutes, so only with `--only setup_off`.
    ctx.step("setup_off", checks::setup_off).await;
    ctx.step("http_mode", checks::http_mode).await;
    ctx.step("configure_options", checks::configure_options)
        .await;
    ctx.step("volume_step", checks::volume_step).await;
    // Needs a driver with press-and-hold, so only with `--only hold`.
    ctx.step("hold", checks::hold).await;
    ctx.step("probe_again", checks::probe_again).await;
    ctx.step("backup_restore", checks::backup_restore).await;
    ctx.step("unreachable", checks::unreachable).await;
    ctx.step("config_file", checks::config_file).await;
    ctx.step("address_lookup", checks::address_lookup).await;
    ctx.step("driver_restart", checks::driver_restart).await;
    // A measurement, so only with `--only start_commands`.
    ctx.step("start_commands", checks::start_commands).await;
    ctx.step("debug_log", checks::debug_log).await;
    ctx.step("python_config", checks::python_config).await;
    ctx.step("broken_config", checks::broken_config).await;
    ctx.step("select_sweep", checks::select_sweep).await;
    ctx.step("extra_entities", checks::extra_entities).await;
    ctx.step("sound_number_steps", checks::sound_number_steps)
        .await;
    ctx.step("settings_restore", checks::settings_restore).await;
    ctx.step("simple_commands", checks::simple_commands).await;
    // Takes long, so only with `--only receiver_restart`.
    ctx.step("receiver_restart", checks::receiver_restart).await;
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Options for tests, with these sources to avoid.
    pub fn options(avoid: &[&str]) -> Options {
        Options {
            address: String::new(),
            build: Build::Cargo,
            release: false,
            only: Vec::new(),
            skip: Vec::new(),
            no_power: false,
            no_oracle: false,
            port: 0,
            commands: PathBuf::new(),
            kinds: Vec::new(),
            avoid_sources: avoid.iter().map(|a| (*a).to_owned()).collect(),
            host_name: None,
            http: false,
        }
    }

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|&n| n.to_owned()).collect()
    }

    #[test]
    fn step_selection() {
        for name in STEPS {
            assert_eq!(
                !OPT_IN_STEPS.contains(&name),
                selected(&[], &[], name),
                "no --only runs {name}"
            );
        }
        let only = names(&["volume"]);
        for name in [
            "volume",
            "setup",
            "entities",
            "states",
            "restore_power",
            "log",
        ] {
            assert!(selected(&only, &[], name), "{name}");
        }
        assert!(!selected(&only, &[], "metadata"));
        assert!(!selected(&only, &[], "mute"));
        assert!(!selected(&only, &only, "volume"), "--skip wins");
        for name in OPT_IN_STEPS {
            assert!(selected(&names(&[name]), &[], name), "--only runs {name}");
        }
        assert!(!selected(&[], &names(&["mute"]), "mute"));
        let end = names(&["restore_power", "log"]);
        for name in END_STEPS {
            assert!(selected(&[], &end, name), "--skip keeps {name}");
            assert!(
                selected(&names(&["mute"]), &end, name),
                "--only keeps {name}"
            );
        }
    }

    #[test]
    fn after_a_stop_only_the_end_steps_run() {
        let only = names(&["volume"]);
        let skip = names(&["restore_power", "log", "mute"]);
        for name in STEPS {
            let end = END_STEPS.contains(&name);
            assert_eq!(end, runs(&[], &[], true, name), "{name}");
            assert_eq!(end, runs(&only, &[], true, name), "--only, {name}");
            assert_eq!(end, runs(&[], &skip, true, name), "--skip, {name}");
            assert_eq!(
                selected(&only, &skip, name),
                runs(&only, &skip, false, name),
                "no stop, {name}"
            );
        }
    }

    #[test]
    fn stop_line_holds_the_rises_of_the_stopped_step() {
        let ran = Duration::from_millis(1500);
        let none = checks::Rises::default();
        let (line, failed) = stop_text(Some(("volume", ran)), Stop::CtrlC, None, &none);
        assert_eq!(
            format!("STOP  volume (1500 ms): stopped by Ctrl-C. {STOP_LEFT}"),
            line
        );
        assert!(!failed);
        let (line, _) = stop_text(Some(("volume", ran)), Stop::Hangup, None, &none);
        assert_eq!(
            format!("STOP  volume (1500 ms): stopped by SIGHUP. {STOP_LEFT}"),
            line
        );
        let lowered = checks::Rises {
            texts: vec!["a".to_owned(), "b".to_owned()],
            stop: false,
        };
        let (line, failed) = stop_text(
            Some(("volume", ran)),
            Stop::CtrlC,
            Some("no driver"),
            &lowered,
        );
        assert_eq!(
            format!(
                "STOP  volume (1500 ms): stopped by Ctrl-C. {STOP_LEFT}. The driver is not ready \
                 for the end steps: no driver. FAIL, volume failures of this step: a; b"
            ),
            line
        );
        assert!(failed);
        let stop = checks::Rises {
            texts: vec!["a".to_owned()],
            stop: true,
        };
        let (line, failed) = stop_text(Some(("volume", ran)), Stop::CtrlC, None, &stop);
        assert!(
            line.ends_with(". FAIL, volume failures of this step: a; stop: no more sound prompts"),
            "{line}"
        );
        assert!(failed);
        let (line, failed) = stop_text(None, Stop::Terminate, None, &stop);
        assert_eq!("STOP  stopped by SIGTERM between two steps", line);
        assert!(!failed, "the rises are from a step that ended");
    }

    #[test]
    fn hard_stop_lines() {
        let ran = Duration::from_millis(1500);
        let none = checks::Rises::default();
        // A signal that ends the tool at once: no text about the end steps.
        assert_eq!(
            (
                "STOP  restore_power (1500 ms): stopped by SIGTERM".to_owned(),
                false
            ),
            hard_stop_text("restore_power", ran, Stop::Terminate, None, &none)
        );
        let (second, failed) = hard_stop_text("volume", ran, Stop::CtrlC, Some(Stop::Quit), &none);
        assert_eq!(
            "STOP  volume (1500 ms): stopped by SIGQUIT, then Ctrl-C came before the end steps",
            second
        );
        assert!(!failed);
        let rise = checks::Rises {
            texts: vec!["a".to_owned()],
            stop: false,
        };
        assert_eq!(
            (
                "STOP  volume (1500 ms): stopped by Ctrl-C. FAIL, volume failures of this step: a"
                    .to_owned(),
                true
            ),
            hard_stop_text("volume", ran, Stop::CtrlC, None, &rise)
        );
    }

    #[test]
    fn exit_codes() {
        assert_eq!(0, exit_code(0, None, None));
        assert_eq!(1, exit_code(3, None, None));
        // A signal that stopped the checks.
        let stopped = |stop| Some(First::Stopped(stop));
        assert_eq!(130, exit_code(0, stopped(Stop::CtrlC), None));
        assert_eq!(130, exit_code(2, stopped(Stop::CtrlC), None));
        assert_eq!(143, exit_code(2, stopped(Stop::Terminate), None));
        assert_eq!(129, exit_code(0, stopped(Stop::Hangup), None));
        assert_eq!(131, exit_code(1, stopped(Stop::Quit), None));
        // A signal that came while the end steps ran.
        let noted = |stop| Some(First::Noted(stop));
        assert_eq!(143, exit_code(1, noted(Stop::Terminate), None));
        assert_eq!(129, exit_code(0, noted(Stop::Hangup), None));
        // A signal after the last step wins over the first signal.
        assert_eq!(131, exit_code(1, None, Some(Stop::Quit)));
        let late = Some(Stop::CtrlC);
        assert_eq!(130, exit_code(1, noted(Stop::Terminate), late));
        assert_eq!(130, exit_code(0, stopped(Stop::Hangup), late));
    }

    #[tokio::test]
    async fn a_waiting_stop_signal_wins_over_the_work() {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let mut stops = Stops::new(rx);
        assert_eq!(Ok(1), until_stop(&mut stops, async { 1 }).await);
        assert_eq!(None, stops.try_next());
        tx.send(Stop::CtrlC).expect("send");
        tx.send(Stop::Quit).expect("send");
        assert_eq!(Err(Stop::CtrlC), until_stop(&mut stops, async { 1 }).await);
        assert_eq!(Some(Stop::Quit), stops.try_next());
        // The work that waits is dropped at a signal.
        let work = std::future::pending::<()>();
        tx.send(Stop::Terminate).expect("send");
        assert_eq!(Err(Stop::Terminate), until_stop(&mut stops, work).await);
        // Without a sender, only the work counts.
        drop(tx);
        assert_eq!(Ok(2), until_stop(&mut stops, async { 2 }).await);
    }

    #[tokio::test]
    async fn a_hangup_counts_only_as_the_first_signal() {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let mut stops = Stops::new(rx);
        for stop in [Stop::Hangup, Stop::Hangup, Stop::CtrlC, Stop::Hangup] {
            tx.send(stop).expect("send");
        }
        assert_eq!(Stop::Hangup, stops.next().await);
        assert_eq!(
            Stop::CtrlC,
            stops.next().await,
            "the second SIGHUP is left out"
        );
        assert_eq!(None, stops.try_next(), "the third SIGHUP is left out");
        // The end steps are not stopped by a SIGHUP that follows the first.
        tx.send(Stop::Hangup).expect("send");
        assert_eq!(Ok(1), until_stop(&mut stops, async { 1 }).await);
        tx.send(Stop::CtrlC).expect("send");
        tx.send(Stop::CtrlC).expect("send");
        assert_eq!(Some(Stop::CtrlC), stops.try_next());
        assert_eq!(Some(Stop::CtrlC), stops.try_next(), "each Ctrl-C counts");
        // A SIGHUP after each other signal is left out.
        for first in [Stop::CtrlC, Stop::Terminate, Stop::Quit] {
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            let mut stops = Stops::new(rx);
            tx.send(first).expect("send");
            tx.send(Stop::Hangup).expect("send");
            assert_eq!(Some(first), stops.try_next());
            assert_eq!(None, stops.try_next(), "SIGHUP after {}", first.name());
        }
    }

    /// A future that is ready at its second poll.
    async fn second_poll() -> u8 {
        tokio::task::yield_now().await;
        1
    }

    #[tokio::test]
    async fn a_first_signal_in_the_end_steps_is_noted_and_a_second_ends_them() {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let mut stops = Stops::new(rx);
        // No signal: the work ends.
        assert_eq!((Ok(1), None), to_end(&mut stops, None, async { 1 }).await);
        // A first signal that waits at the start is noted, and the work still ends.
        tx.send(Stop::Terminate).expect("send");
        assert_eq!(
            (Ok(1), Some(First::Noted(Stop::Terminate))),
            to_end(&mut stops, None, second_poll()).await
        );
        // A second signal ends the work, and the first one is still given.
        tx.send(Stop::Quit).expect("send");
        tx.send(Stop::CtrlC).expect("send");
        let work = std::future::pending::<()>();
        assert_eq!(
            (Err(Stop::CtrlC), Some(First::Noted(Stop::Quit))),
            to_end(&mut stops, None, work).await
        );
        // A signal that comes while the work waits is noted, and the work goes on where it was.
        let (go, wait) = tokio::sync::oneshot::channel::<u8>();
        let sender = tx.clone();
        let signal = async move {
            tokio::task::yield_now().await;
            sender.send(Stop::CtrlC).expect("send");
            tokio::task::yield_now().await;
            go.send(7).expect("send");
        };
        let (got, ()) = tokio::join!(to_end(&mut stops, None, wait), signal);
        assert_eq!((Ok(Ok(7)), Some(First::Noted(Stop::CtrlC))), got);
        // After a signal that stopped the checks, the first signal here ends the work, and the
        // signal that stopped the checks is still given.
        tx.send(Stop::CtrlC).expect("send");
        let work = std::future::pending::<()>();
        let stopped = Some(First::Stopped(Stop::Terminate));
        assert_eq!(
            (Err(Stop::CtrlC), stopped),
            to_end(&mut stops, stopped, work).await
        );
        // Without a signal it is given as it is.
        assert_eq!(
            (Ok(1), stopped),
            to_end(&mut stops, stopped, async { 1 }).await
        );
    }

    #[tokio::test]
    async fn a_second_hangup_does_not_end_the_end_steps() {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let mut stops = Stops::new(rx);
        // SIGHUP is noted, and the SIGHUP after it does not count.
        tx.send(Stop::Hangup).expect("send");
        tx.send(Stop::Hangup).expect("send");
        assert_eq!(
            (Ok(1), Some(First::Noted(Stop::Hangup))),
            to_end(&mut stops, None, second_poll()).await
        );
        // The same after a SIGHUP that stopped the checks.
        let stopped = Some(First::Stopped(Stop::Hangup));
        tx.send(Stop::Hangup).expect("send");
        assert_eq!(
            (Ok(1), stopped),
            to_end(&mut stops, stopped, second_poll()).await
        );
        // Another signal after the SIGHUP ends the work.
        tx.send(Stop::Terminate).expect("send");
        let work = std::future::pending::<()>();
        assert_eq!(
            (Err(Stop::Terminate), stopped),
            to_end(&mut stops, stopped, work).await
        );
    }

    #[tokio::test]
    async fn a_hangup_after_ctrl_c_does_not_end_the_end_steps() {
        // Ctrl-C stopped the checks, then SIGHUP comes while the end steps run.
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let mut stops = Stops::new(rx);
        tx.send(Stop::CtrlC).expect("send");
        let work = std::future::pending::<()>();
        assert_eq!(Err(Stop::CtrlC), until_stop(&mut stops, work).await);
        tx.send(Stop::Hangup).expect("send");
        let stopped = Some(First::Stopped(Stop::CtrlC));
        assert_eq!(
            (Ok(1), stopped),
            to_end(&mut stops, stopped, second_poll()).await
        );
        assert_eq!(None, stops.try_next());
        // Ctrl-C is noted in the end steps, then SIGHUP comes: Ctrl-C stays the noted signal.
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let mut stops = Stops::new(rx);
        tx.send(Stop::CtrlC).expect("send");
        tx.send(Stop::Hangup).expect("send");
        assert_eq!(
            (Ok(1), Some(First::Noted(Stop::CtrlC))),
            to_end(&mut stops, None, second_poll()).await
        );
    }

    #[tokio::test]
    async fn a_hangup_is_never_the_signal_that_ends_the_end_steps() {
        // SIGTERM, SIGHUP, SIGTERM: the third signal ends the work.
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let mut stops = Stops::new(rx);
        for stop in [Stop::Terminate, Stop::Hangup, Stop::Terminate] {
            tx.send(stop).expect("send");
        }
        let work = std::future::pending::<()>();
        assert_eq!(
            (Err(Stop::Terminate), Some(First::Noted(Stop::Terminate))),
            to_end(&mut stops, None, work).await
        );
        // SIGHUP, SIGTERM: the SIGTERM ends the work.
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let mut stops = Stops::new(rx);
        tx.send(Stop::Hangup).expect("send");
        tx.send(Stop::Terminate).expect("send");
        let work = std::future::pending::<()>();
        assert_eq!(
            (Err(Stop::Terminate), Some(First::Noted(Stop::Hangup))),
            to_end(&mut stops, None, work).await
        );
    }

    #[test]
    fn the_stop_texts_fit_each_signal() {
        for text in [STOP_TEXT, NOTED_STOP_TEXT] {
            assert!(
                text.ends_with(
                    "A second signal that is not SIGHUP, for example Ctrl-C, ends the tool at once"
                ),
                "{text}"
            );
            // A SIGHUP that is sent again does not end the tool, so the text must not ask for
            // the same signal again.
            assert!(!text.contains("again"), "{text}");
        }
    }

    /// A signal to this process comes out of [`Stops::listen`] and does not end the process.
    /// The handlers for SIGINT, SIGTERM, SIGHUP and SIGQUIT stay in the test process after this
    /// test, so Ctrl-C does not end the test binary then. End a test run that hangs with
    /// `kill -KILL <pid>`.
    #[cfg(unix)]
    #[tokio::test]
    async fn signals_are_taken() {
        use tokio::signal::unix::{SignalKind, signal};
        let _serial = driver::TEST_SERIAL.lock().await;
        // If a signal cannot be taken, the test fails here and sends no signal to itself.
        for kind in [
            SignalKind::interrupt(),
            SignalKind::hangup(),
            SignalKind::terminate(),
            SignalKind::quit(),
        ] {
            drop(signal(kind).expect("take the signal"));
        }
        let mut stops = Stops::listen();
        let pid = std::process::id().to_string();
        // SIGHUP is first: it counts only as the first signal.
        for (flag, stop) in [
            ("-HUP", Stop::Hangup),
            ("-INT", Stop::CtrlC),
            ("-TERM", Stop::Terminate),
            ("-QUIT", Stop::Quit),
        ] {
            let status = std::process::Command::new("kill")
                .args([flag, &pid])
                .status()
                .expect("kill");
            assert!(status.success());
            let got = tokio::time::timeout(Duration::from_secs(5), stops.next()).await;
            assert_eq!(Ok(stop), got);
        }
    }

    #[test]
    fn summaries_and_results_text() {
        assert_eq!(
            "0 checks failed, 2 skipped",
            summary_text(0, 2, None, End::Complete)
        );
        assert_eq!(
            "1 checks failed, 0 skipped, stopped by Ctrl-C",
            summary_text(1, 0, Some(First::Stopped(Stop::CtrlC)), End::Complete)
        );
        assert_eq!(
            "1 checks failed, 0 skipped, stopped by SIGTERM",
            summary_text(1, 0, Some(First::Stopped(Stop::Terminate)), End::Complete)
        );
        assert_eq!(
            "1 checks failed, 0 skipped, SIGHUP after the last step",
            summary_text(1, 0, None, End::Late(Stop::Hangup))
        );
        assert_eq!(
            "0 checks failed, 0 skipped, stopped by Ctrl-C, Ctrl-C after the last step",
            summary_text(
                0,
                0,
                Some(First::Stopped(Stop::CtrlC)),
                End::Late(Stop::CtrlC)
            )
        );
        assert_eq!(
            "1 checks failed, 0 skipped, SIGTERM while the end steps ran",
            summary_text(1, 0, Some(First::Noted(Stop::Terminate)), End::Complete)
        );
        assert_eq!(
            "0 checks failed, 0 skipped, SIGHUP while the end steps ran, Ctrl-C after the last \
             step",
            summary_text(
                0,
                0,
                Some(First::Noted(Stop::Hangup)),
                End::Late(Stop::CtrlC)
            )
        );
        assert_eq!(
            "NOT COMPLETE: the run was ended at once by SIGQUIT, the receiver may not be set \
             back. Until then: 0 checks failed, 1 skipped, Ctrl-C while the end steps ran",
            summary_text(0, 1, Some(First::Noted(Stop::CtrlC)), End::Hard(Stop::Quit))
        );
        let hard = summary_text(
            1,
            2,
            Some(First::Stopped(Stop::Hangup)),
            End::Hard(Stop::CtrlC),
        );
        assert_eq!(
            "NOT COMPLETE: the run was ended at once by Ctrl-C, the receiver may not be set \
             back. Until then: 1 checks failed, 2 skipped, stopped by SIGHUP",
            hard
        );
        assert!(
            summary_text(0, 0, None, End::Hard(Stop::Terminate))
                .starts_with(&format!("{NOT_COMPLETE}SIGTERM, "))
        );
        let report = ["PASS  a (1 ms)".to_owned(), "STOP  b (2 ms): x".to_owned()];
        let text = results_text(&report, &hard);
        assert_eq!(
            format!("PASS  a (1 ms)\nSTOP  b (2 ms): x\n\n{hard}\n"),
            text
        );
        assert_eq!(text.len(), text.capacity(), "one allocation");
        assert_eq!("\nsummary\n", results_text(&[], "summary"));
    }

    #[test]
    fn the_results_file_is_written_with_its_folder() {
        let dir = std::env::temp_dir().join(format!("remote-sim-results-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join("sub").join("results.md");
        write_results(&file, &["PASS  a (1 ms)".to_owned()], "summary").expect("write");
        assert_eq!(
            "PASS  a (1 ms)\n\nsummary\n",
            std::fs::read_to_string(&file).expect("read")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn step_lists_are_parts_of_steps() {
        for name in BASE_STEPS.iter().chain(&END_STEPS).chain(&OPT_IN_STEPS) {
            assert!(STEPS.contains(name), "{name}");
        }
        for name in OPT_IN_STEPS {
            assert!(
                !BASE_STEPS.contains(&name) && !END_STEPS.contains(&name),
                "{name}"
            );
            assert!(!selected(&[], &[], name), "{name} runs without --only");
        }
    }

    /// Body of the fn that starts with `head`.
    fn body<'a>(src: &'a str, head: &str) -> &'a str {
        let start = src.find(head).unwrap_or_else(|| panic!("{head}"));
        let len = src[start..].find("\n}\n").expect("end of fn");
        &src[start..start + len]
    }

    /// `STEPS` has the steps of `first_steps`, `middle_steps` and `end_steps` in the order they
    /// run.
    #[test]
    fn steps_match_run() {
        let src = include_str!("main.rs");
        let middle = body(src, "async fn middle_steps(");
        let first = body(src, "async fn first_steps(");
        let end = body(src, "async fn end_steps(");
        // The end steps also run when a base step fails or the checks are stopped, so they have
        // their own fn, which `run` calls after the other steps.
        let run_fn = body(src, "async fn run(");
        let first_at = run_fn.find("first_steps(ctx)").expect("first_steps in run");
        let end_at = run_fn.find("end_steps(ctx)").expect("end_steps in run");
        assert!(end_at > first_at, "end_steps not after first_steps");
        assert!(!run_fn.contains("ctx.step("), "a step in run itself");
        // The notice of the first signal goes to stderr.
        assert!(
            run_fn.contains(r#"say(format_args!("\n{}: {STOP_TEXT}", stop.name()));"#),
            "the stop notice is not written with say"
        );
        assert_eq!(
            END_STEPS.len(),
            end.matches("ctx.step(\"").count(),
            "end_steps has other steps"
        );
        for name in END_STEPS {
            let call = format!("ctx.step(\"{name}\"");
            assert!(!middle.contains(&call), "{name} in middle_steps");
            assert!(!first.contains(&call), "{name} in first_steps");
            assert!(end.contains(&call), "{name} not in end_steps");
        }
        let run = first.replace("middle_steps(ctx).await", middle) + end;
        let mut last = 0;
        for name in STEPS {
            let at = run
                .find(&format!("ctx.step(\"{name}\""))
                .unwrap_or_else(|| panic!("{name} not in run"));
            assert!(at > last, "{name} out of order");
            last = at;
        }
        assert_eq!(
            STEPS.len(),
            run.matches("ctx.step(\"").count(),
            "a step of run is not in STEPS"
        );
        // The base steps run before the middle steps; the end steps run last.
        let middle_at = run.find("async fn middle_steps(").expect("middle_steps");
        for name in BASE_STEPS {
            let at = run.find(&format!("ctx.step(\"{name}\"")).expect(name);
            assert!(at < middle_at, "{name} is not a base step");
        }
        assert!(STEPS.ends_with(&END_STEPS), "end steps are not last");
    }

    fn parse(args: &[&str]) -> Result<Options, String> {
        parse_from(args.iter().map(|&a| a.to_owned()))
    }

    #[test]
    fn step_names() {
        let only = |v: &str| step_list("--only", Some(v.to_owned()));
        assert_eq!(Ok(names(&["volume", "log"])), only("volume,log"));
        assert_eq!(Ok(names(&["volume", "log"])), only(" volume , log "));
        assert!(step_list("--only", None).is_err(), "missing value");
        for bad in ["", " ", "volum", "volume,", "volume, ", "a,,b", ",volume"] {
            let e = only(bad).expect_err(bad);
            assert!(e.contains("Steps: metadata, setup"), "{e}");
        }
    }

    #[test]
    fn only_and_skip_can_repeat() {
        let opt = parse(&[
            "192.0.2.1",
            "--only",
            "mute",
            "--only",
            "volume,power",
            "--skip",
            "heos",
            "--skip",
            "log",
        ])
        .expect("valid");
        assert_eq!("192.0.2.1", opt.address);
        assert_eq!(names(&["mute", "volume", "power"]), opt.only);
        assert_eq!(names(&["heos", "log"]), opt.skip);
        assert!(parse(&["192.0.2.1", "--only", "mutee"]).is_err());
        assert!(parse(&["192.0.2.1", "--skip", ""]).is_err());
        assert!(parse(&["192.0.2.1", "--skip"]).is_err());
        let opt = parse(&[
            "192.0.2.1",
            "--avoid-sources",
            "cable",
            "--avoid-sources",
            "bluray",
        ])
        .expect("valid");
        assert_eq!(names(&["cable", "bluray"]), opt.avoid_sources);
        let opt = parse(&["192.0.2.1", "--kinds", "dimmer", "--kinds", "eco"]).expect("valid");
        assert_eq!(names(&["dimmer", "eco"]), opt.kinds);
    }

    #[test]
    fn list_names_are_trimmed_and_one_address_is_allowed() {
        let opt = parse(&["192.0.2.1", "--avoid-sources", "bluray, cable"]).expect("valid");
        assert_eq!(names(&["bluray", "cable"]), opt.avoid_sources);
        assert!(!opt.may_select("CABLE"));
        let Err(e) = parse(&["192.0.2.1", "--avoid-sources", "bluray,", "cable"]) else {
            panic!("two addresses accepted");
        };
        assert!(e.contains("more than one receiver address"), "{e}");
    }

    #[test]
    fn host_name_option() {
        assert!(parse(&["192.0.2.1", "--host-name"]).is_err(), "missing");
        assert!(parse(&["192.0.2.1", "--host-name", ""]).is_err(), "empty");
        assert!(
            parse(&["192.0.2.1", "--host-name", "--no-power"]).is_err(),
            "option"
        );
        let opt = parse(&["192.0.2.1", "--host-name", "avr"]).expect("valid");
        assert_eq!(opt.host_name.as_deref(), Some("avr"));
    }

    #[test]
    fn no_build_option() {
        let build = |args: &[&str]| parse(args).expect("valid").build;
        assert_eq!(Build::Cargo, build(&["192.0.2.1"]));
        assert_eq!(Build::Repo, build(&["192.0.2.1", "--no-build"]));
        let custom = Build::Custom(PathBuf::from("/bin/driver"));
        assert_eq!(custom, build(&["192.0.2.1", "--driver", "/bin/driver"]));
        assert_eq!(
            custom,
            build(&["192.0.2.1", "--driver", "/bin/driver", "--no-build"])
        );
        assert_eq!(
            custom,
            build(&["192.0.2.1", "--no-build", "--driver", "/bin/driver"])
        );
        assert!(parse(&["192.0.2.1", "--driver"]).is_err(), "no path");
    }

    #[test]
    fn release_option() {
        let opt = |args: &[&str]| parse(args).expect("valid");
        assert!(!opt(&["192.0.2.1"]).release);
        assert!(!opt(&["192.0.2.1", "--no-build"]).release);
        assert!(opt(&["192.0.2.1", "--release"]).release);
        let repo = opt(&["192.0.2.1", "--no-build", "--release"]);
        assert_eq!((&Build::Repo, true), (&repo.build, repo.release));
        assert_eq!(["build", "--locked"], build_args(false));
        assert_eq!(["build", "--release", "--locked"], build_args(true));
    }

    #[test]
    fn old_driver_binary() {
        use std::time::{Duration, SystemTime};
        let root = std::env::temp_dir().join(format!("remote-sim-old-{}", std::process::id()));
        let bin = root.join("target/release/driver");
        let custom = Build::Custom(bin.clone());
        std::fs::create_dir_all(bin.parent().expect("parent")).expect("target");
        std::fs::create_dir_all(root.join("src/sub")).expect("src");
        std::fs::write(root.join("Cargo.toml"), "").expect("Cargo.toml");
        std::fs::write(root.join("src/sub/a.rs"), "").expect("source");
        let set = |time: SystemTime| {
            std::fs::File::options()
                .create(true)
                .truncate(false)
                .write(true)
                .open(&bin)
                .and_then(|f| f.set_modified(time))
                .expect("set time");
        };
        let now = SystemTime::now();
        set(now - Duration::from_secs(100));
        let warning = old_driver(&bin, &custom).expect("older than the source");
        assert!(
            warning.contains("run cargo build --release (ignore"),
            "{warning}"
        );
        let warning = old_driver(&bin, &Build::Repo).expect("older than the source");
        assert!(
            warning.contains("run cargo build --release --locked or leave out --no-build (ignore"),
            "{warning}"
        );
        let dev = root.join("target/debug/driver");
        std::fs::create_dir_all(dev.parent().expect("parent")).expect("target");
        std::fs::write(&dev, "").expect("dev binary");
        std::fs::File::options()
            .write(true)
            .open(&dev)
            .and_then(|f| f.set_modified(now - Duration::from_secs(100)))
            .expect("set time");
        let warning = old_driver(&dev, &Build::Repo).expect("older than the source");
        assert!(
            warning.contains("run cargo build --locked or leave out --no-build (ignore"),
            "{warning}"
        );
        std::fs::remove_file(root.join("Cargo.toml")).expect("remove Cargo.toml");
        assert!(old_driver(&bin, &custom).is_none(), "not in a repo");
        std::fs::write(root.join("Cargo.toml"), "").expect("Cargo.toml");
        set(now + Duration::from_secs(100));
        assert!(old_driver(&bin, &custom).is_none(), "newer than the source");
        // Only Cargo.lock is newer, as after a dependency update.
        let age = |path: &Path, time: SystemTime| {
            std::fs::File::options()
                .write(true)
                .open(path)
                .and_then(|f| f.set_modified(time))
                .expect("set time");
        };
        age(&root.join("src/sub/a.rs"), now - Duration::from_secs(300));
        age(&root.join("Cargo.toml"), now - Duration::from_secs(300));
        set(now - Duration::from_secs(100));
        assert!(old_driver(&bin, &custom).is_none(), "older source");
        std::fs::write(root.join("Cargo.lock"), "").expect("Cargo.lock");
        assert!(old_driver(&bin, &custom).is_some(), "newer Cargo.lock");
        assert!(
            old_driver(&root.join("missing"), &custom).is_none(),
            "no binary"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn driver_binary_choice() {
        let custom = PathBuf::from("/no/such/driver");
        assert_eq!(
            Err("/no/such/driver not found. Check the path of --driver".to_owned()),
            driver_bin(&Build::Custom(custom.clone()), false).await
        );
        assert_eq!(
            Err(
                "/no/such/driver not found. Build it or leave out --no-build, or use --driver \
                 <path>"
                    .to_owned()
            ),
            existing_repo_bin(custom)
        );
        let file = std::env::temp_dir().join(format!("remote-sim-repo-bin-{}", std::process::id()));
        std::fs::write(&file, "").expect("write");
        assert_eq!(Ok(file.clone()), existing_repo_bin(file.clone()));
        assert_eq!(
            Ok(file.clone()),
            driver_bin(&Build::Custom(file.clone()), false).await,
            "a file is taken as it is"
        );
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn the_driver_binary_is_taken_from_the_cargo_messages() {
        let bin = r#"{"reason":"compiler-artifact","target":{"kind":["bin"],"name":"uc-intg-denonmarantz"},"executable":"/t/release/uc-intg-denonmarantz","fresh":true}"#;
        assert_eq!(
            Some(PathBuf::from("/t/release/uc-intg-denonmarantz")),
            artifact_executable(bin)
        );
        let other = r#"{"reason":"compiler-artifact","target":{"kind":["bin"],"name":"other"},"executable":"/t/release/other"}"#;
        assert_eq!(None, artifact_executable(other));
        let lib = r#"{"reason":"compiler-artifact","target":{"kind":["lib"],"name":"uc-intg-denonmarantz"},"executable":null}"#;
        assert_eq!(None, artifact_executable(lib));
        let test = r#"{"reason":"compiler-artifact","target":{"kind":["test"],"name":"uc-intg-denonmarantz"},"executable":"/t/release/deps/uc_intg_denonmarantz-1"}"#;
        assert_eq!(None, artifact_executable(test));
        assert_eq!(
            None,
            artifact_executable(r#"{"reason":"build-finished","success":true}"#)
        );
        assert_eq!(None, artifact_executable("not json \"executable\":\""));
    }

    #[test]
    fn list_options_refuse_bad_values() {
        for flag in ["--kinds", "--avoid-sources"] {
            let e = parse(&["192.0.2.1", flag]).err();
            assert!(
                e.is_some_and(|e| e.contains("needs names")),
                "{flag} missing"
            );
            let e = parse(&["192.0.2.1", flag, "--no-power"]).err();
            assert!(
                e.is_some_and(|e| e.contains("not the option")),
                "{flag} option"
            );
            for empty in ["", ",", " ", " , "] {
                let e = parse(&["192.0.2.1", flag, empty]).err();
                assert!(
                    e.is_some_and(|e| e.contains("no names")),
                    "{flag} {empty:?}"
                );
            }
            assert_eq!(
                Ok(names(&["a", "b"])),
                name_list(flag, Some("a,,b,".to_owned()))
            );
        }
    }

    #[test]
    fn base_steps_cannot_be_skipped() {
        for name in BASE_STEPS {
            let e = parse(&["192.0.2.1", "--skip", &format!("mute,{name}")]).err();
            let e = e.unwrap_or_else(|| panic!("{name} was skipped"));
            assert!(e.contains("cannot be skipped"), "{e}");
        }
        assert!(parse(&["192.0.2.1", "--skip", "metadata"]).is_ok());
    }

    #[test]
    fn skipped_end_steps_give_a_note() {
        assert_eq!(None, skip_note(&names(&["mute"])));
        assert_eq!(
            Some("restore_power and log always run".to_owned()),
            skip_note(&names(&["mute", "log"]))
        );
    }

    #[test]
    fn default_paths_are_in_the_repository() {
        let opt = parse(&["192.0.2.1"]).expect("valid");
        assert!(repo_bin(false).ends_with("target/debug/uc-intg-denonmarantz"));
        assert!(repo_bin(true).ends_with("target/release/uc-intg-denonmarantz"));
        assert!(repo_bin(false).starts_with(repo_root()));
        assert!(opt.commands.starts_with(repo_root()));
        assert!(repo_root().join("resources/commands.tsv").is_file());
    }

    #[test]
    fn avoid_file_names_are_split_by_commas_and_lines() {
        assert_eq!(
            names(&["Cable", "Blu-ray", "Game"]),
            avoid_names(" Cable ,\n\nBlu-ray\r\nGame,")
        );
        assert_eq!(names(&["Cable"]), avoid_names("\u{feff}Cable\n"));
        assert!(avoid_names("\n , \n").is_empty());
        let missing = std::env::temp_dir().join("remote-sim-no-such-avoid-file.txt");
        assert_eq!(Ok(Vec::new()), read_avoid_file(&missing));
        assert!(read_avoid_file(&std::env::temp_dir()).is_err(), "a folder");
    }

    #[test]
    fn the_avoid_file_is_ignored_by_git() {
        let ignore = include_str!("../../../.gitignore");
        let path = format!("/tools/remote-sim/{AVOID_FILE}");
        assert!(
            ignore.lines().any(|l| l == path),
            "{path} not in .gitignore"
        );
    }

    #[test]
    fn without_sources_to_avoid_no_source_is_selected() {
        assert!(!options(&[]).may_select("Apple TV"));
        let opt = options(&["Cable"]);
        assert!(opt.may_select("Apple TV"));
        assert!(!opt.may_select("CABLE Box"));
    }
}
