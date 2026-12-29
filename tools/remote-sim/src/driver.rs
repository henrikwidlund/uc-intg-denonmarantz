// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! The driver as a child process. mDNS is off.

pub mod log;

use crate::Fail;
use log::LogText;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::time::{Duration, Instant};
use tokio::net::TcpStream;
use tokio::process::{Child, Command};
use tokio::time::sleep;

/// A byte position in the driver log. Outside tests, only the code of the `driver` module makes
/// one, so a line index or a length cannot be used as a mark.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LogMark(u64);

impl LogMark {
    /// The start of the log.
    pub const START: Self = Self(0);

    /// A mark at byte `at`.
    #[cfg(test)]
    pub const fn at(at: u64) -> Self {
        Self(at)
    }
}

pub struct Driver {
    bin: PathBuf,
    pub dir: PathBuf,
    pub port: u16,
    /// Only the log methods of this type read this file.
    log: PathBuf,
    child: Option<Child>,
}

impl Driver {
    pub fn new(bin: &Path, dir: &Path, port: u16) -> Self {
        Self {
            bin: bin.to_owned(),
            dir: dir.to_owned(),
            port,
            log: dir.join("driver.log"),
            child: None,
        }
    }

    /// Start the driver with [`log_filter`] as `RUST_LOG`.
    pub async fn start(&mut self) -> Result<(), Fail> {
        self.start_with(true).await
    }

    /// Start the driver. The driver never gets `UC_LOG_LEVEL`. Without `rust_log` it also gets no
    /// `RUST_LOG`, so the level chosen on the log level page of the setup, or else info, is used.
    pub async fn start_with(&mut self, rust_log: bool) -> Result<(), Fail> {
        self.stop().await;
        // Another process on the port would look like a started driver.
        check_port_free(self.port).await?;
        // The child process needs a file of the standard library.
        let log = tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log)
            .await?
            .into_std()
            .await;
        let child = self
            .command(rust_log)
            .stdout(log.try_clone()?)
            .stderr(log)
            .spawn()
            .map_err(|e| Fail::new(format!("cannot start {}: {e}", self.bin.display())))?;
        self.child = Some(child);
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            // The process check comes first: a port that answers counts only while the driver runs.
            if let Some(status) = self
                .child
                .as_mut()
                .and_then(|c| c.try_wait().ok().flatten())
            {
                return Err(Fail::new(format!("the driver ended at start: {status}")));
            }
            if listens(self.port).await {
                return Ok(());
            }
            if Instant::now() > deadline {
                return Err(Fail::new("the driver does not listen after 10 s"));
            }
            sleep(Duration::from_millis(50)).await;
        }
    }

    /// The command that starts the driver, without its output. The child has no input, is
    /// killed when it is dropped and, on unix, has its own process group: a signal of the
    /// terminal, for example Ctrl-C, does not go to it.
    fn command(&self, rust_log: bool) -> Command {
        let mut command = Command::new(&self.bin);
        command
            .env("UC_CONFIG_HOME", &self.dir)
            .env("UC_INTEGRATION_INTERFACE", "127.0.0.1")
            .env("UC_INTEGRATION_HTTP_PORT", self.port.to_string())
            .env("UC_DISABLE_MDNS_PUBLISH", "true");
        // The traced messages mark when the driver got an event, see `LogLine::is_traced_in`.
        // `ucr-integration` logs them only if its target is at debug.
        command
            .env("UC_API_MSG_TRACING", "in")
            .env_remove("UC_LOG_LEVEL");
        if rust_log {
            command.env(
                "RUST_LOG",
                log_filter(std::env::var("RUST_LOG").ok().as_deref()),
            );
        } else {
            command.env_remove("RUST_LOG");
        }
        command.stdin(Stdio::null()).kill_on_drop(true);
        #[cfg(unix)]
        command.process_group(0);
        command
    }

    /// Stop the driver process and wait until it ended. Does nothing without one. On unix the
    /// driver gets SIGTERM and [`SOFT_STOP`] to end by itself. A driver that still runs is
    /// killed. Returns the exit status of a driver that ended by itself after SIGTERM.
    pub async fn stop(&mut self) -> Option<ExitStatus> {
        // The child stays in `self.child` until the stop is done: if this future is dropped
        // while it waits, the next `stop` waits for the end of the same process.
        let child = self.child.as_mut()?;
        let soft = soft_stop(child).await;
        if soft.is_none() {
            let _ = child.kill().await;
        }
        self.child = None;
        soft
    }

    /// Stop the driver process with SIGSTOP, as the Remote stops a driver in its standby. It reads
    /// nothing until [`Self::resume`]. Returns whether the signal was sent; never on other systems
    /// than unix.
    pub async fn pause(&self) -> bool {
        #[cfg(unix)]
        if let Some(child) = &self.child {
            return signal(child, "-STOP").await;
        }
        false
    }

    /// Start the driver process again after [`Self::pause`]. Returns whether the signal was sent.
    pub async fn resume(&self) -> bool {
        #[cfg(unix)]
        if let Some(child) = &self.child {
            return signal(child, "-CONT").await;
        }
        false
    }

    pub fn alive(&mut self) -> bool {
        self.child
            .as_mut()
            .is_some_and(|c| c.try_wait().ok().flatten().is_none())
    }

    pub fn config_file(&self) -> PathBuf {
        self.dir.join("config.json")
    }

    /// The path of the driver log, to show it.
    pub fn log_path(&self) -> &Path {
        &self.log
    }

    /// The whole driver log. Empty if it cannot be read.
    pub async fn log_text(&self) -> LogText {
        self.log_from(LogMark::START).await
    }

    /// The driver log after `start`. Empty if it cannot be read. Bytes that are not UTF-8, for
    /// example a character cut at `start` or at the end of a write, become U+FFFD.
    pub async fn log_from(&self, start: LogMark) -> LogText {
        let text = self.read_from(start).await.map_or_else(String::new, lossy);
        LogText::new(text, start)
    }

    /// The whole lines of the driver log after `start`, and the mark after the last of them. A
    /// line that is still being written is left out. Empty, with `start`, if the log cannot be
    /// read.
    pub async fn log_lines(&self, start: LogMark) -> (LogText, LogMark) {
        let Some(mut bytes) = self.read_from(start).await else {
            return (LogText::new(String::new(), start), start);
        };
        let len = bytes.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
        bytes.truncate(len);
        (
            LogText::new(lossy(bytes), start),
            LogMark(start.0 + len as u64),
        )
    }

    /// The mark after the last whole line of the driver log. Reads the log from the end in
    /// chunks. [`LogMark::START`] if the log has no whole line or cannot be read.
    pub async fn line_end(&self) -> LogMark {
        let path = self.log.clone();
        let end = tokio::task::spawn_blocking(move || {
            line_end_in(&mut std::fs::File::open(path)?, LINE_END_CHUNK)
        });
        LogMark(end.await.ok().and_then(Result::ok).unwrap_or(0))
    }

    /// The last match of `find` in the whole lines of the driver log, and the mark after them.
    /// `find` must give the last match in its text. It gets the end of the log first and more of
    /// it only while it finds nothing. `(None, LogMark::START)` if the log cannot be read.
    pub async fn find_last<T, F>(&self, find: F) -> (Option<T>, LogMark)
    where
        T: Send + 'static,
        F: Fn(&LogText) -> Option<T> + Send + 'static,
    {
        let path = self.log.clone();
        let found = tokio::task::spawn_blocking(move || {
            find_last_in(&mut std::fs::File::open(path)?, LINE_END_CHUNK, find)
        });
        found
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or((None, LogMark::START))
    }

    /// Size of the driver log as a mark. [`LogMark::START`] if it cannot be read. The mark can be
    /// inside a line, see [`Driver::line_end`].
    pub async fn log_size(&self) -> LogMark {
        LogMark(tokio::fs::metadata(&self.log).await.map_or(0, |m| m.len()))
    }

    /// The bytes of the driver log after `start`. `None` if it cannot be read.
    async fn read_from(&self, start: LogMark) -> Option<Vec<u8>> {
        let start = start.0;
        let path = self.log.clone();
        let read = tokio::task::spawn_blocking(move || -> std::io::Result<Vec<u8>> {
            let mut file = std::fs::File::open(path)?;
            let size = file.metadata()?.len().saturating_sub(start);
            let mut bytes = Vec::with_capacity(usize::try_from(size).unwrap_or(0));
            if start > 0 {
                file.seek(SeekFrom::Start(start))?;
            }
            file.read_to_end(&mut bytes)?;
            Ok(bytes)
        });
        read.await.ok()?.ok()
    }
}

/// Longest wait for the driver to end after SIGTERM. The driver needs up to 5 s.
#[cfg(unix)]
const SOFT_STOP: Duration = Duration::from_secs(6);

/// Send SIGTERM to `child` with the `kill` command and wait up to [`SOFT_STOP`] for its end.
/// SIGCONT follows, so a driver that [`Driver::pause`] stopped can end. Returns its exit status,
/// or `None` if it still runs or the signal was not sent.
#[cfg(unix)]
async fn soft_stop(child: &mut Child) -> Option<ExitStatus> {
    if !signal(child, "-TERM").await {
        return None;
    }
    signal(child, "-CONT").await;
    tokio::time::timeout(SOFT_STOP, child.wait())
        .await
        .ok()?
        .ok()
}

/// No SIGTERM on this system.
#[cfg(not(unix))]
#[allow(clippy::unused_async, reason = "the same signature as on unix")]
async fn soft_stop(_child: &mut Child) -> Option<ExitStatus> {
    None
}

/// Send the signal `flag` of the `kill` command, for example `-TERM`, to `child`. Returns whether
/// it was sent.
#[cfg(unix)]
async fn signal(child: &Child, flag: &str) -> bool {
    // No id: the end of the process was read before.
    let Some(pid) = child.id() else {
        return false;
    };
    Command::new("kill")
        .args([flag, &pid.to_string()])
        .status()
        .await
        .is_ok_and(|s| s.success())
}

/// Bytes that [`Driver::line_end`] reads at a time from the end of the log, and the first window
/// of [`Driver::find_last`].
const LINE_END_CHUNK: usize = 64 * 1024;

/// The byte offset after the last `\n` of `file`, or 0 if it has none. Reads `chunk` bytes at a
/// time, from the end.
fn line_end_in<F: Read + Seek>(file: &mut F, chunk: usize) -> std::io::Result<u64> {
    debug_assert!(chunk > 0, "chunk 0 never ends");
    let mut end = file.seek(SeekFrom::End(0))?;
    let chunk = usize::try_from(end).map_or(chunk, |end| end.min(chunk));
    let mut buf = vec![0; chunk];
    while end > 0 {
        let len = usize::try_from(end).map_or(chunk, |end| end.min(chunk));
        let start = end - len as u64;
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(&mut buf[..len])?;
        if let Some(i) = buf[..len].iter().rposition(|&b| b == b'\n') {
            return Ok(start + i as u64 + 1);
        }
        end = start;
    }
    Ok(0)
}

/// The last match of `find` in the whole lines of `file`, and the mark after them. Reads `chunk`
/// bytes before the last line end first, then twice as many each time `find` gives nothing. The
/// first line of the read part is left out unless the part starts at byte 0, because it can be
/// cut.
fn find_last_in<R, T>(
    file: &mut R,
    chunk: usize,
    find: impl Fn(&LogText) -> Option<T>,
) -> std::io::Result<(Option<T>, LogMark)>
where
    R: Read + Seek,
{
    let end = line_end_in(file, chunk)?;
    let mut window = chunk as u64;
    loop {
        let start = end.saturating_sub(window);
        let mut bytes = vec![0; usize::try_from(end - start).unwrap_or(usize::MAX)];
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(&mut bytes)?;
        let skip = if start == 0 {
            0
        } else {
            bytes
                .iter()
                .position(|&b| b == b'\n')
                .map_or(bytes.len(), |i| i + 1)
        };
        bytes.drain(..skip);
        let text = LogText::new(lossy(bytes), LogMark(start + skip as u64));
        if let Some(found) = find(&text) {
            return Ok((Some(found), LogMark(end)));
        }
        if start == 0 {
            return Ok((None, LogMark(end)));
        }
        window = window.saturating_mul(2);
    }
}

/// `bytes` as text. Bytes that are not UTF-8 become U+FFFD. Valid text is not copied.
fn lossy(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

/// Log filter of the driver. Checks read its info and debug lines, and the messages from the
/// Remote that `ucr-integration` traces. A `RUST_LOG` of the caller is added after the default,
/// for example to trace the telnet lines. A level in it for the same target, or a global level,
/// replaces the one in the default.
fn log_filter(caller: Option<&str>) -> String {
    const DEFAULT: &str =
        "info,uc_intg_denonmarantz=debug,denon_marantz=debug,ucr_integration::msg=debug";
    match caller {
        Some(caller) if !caller.is_empty() => format!("{DEFAULT},{caller}"),
        _ => DEFAULT.to_owned(),
    }
}

/// True if a process listens on `port` on 127.0.0.1. A connect that the system gives `port` as
/// its own port connects to itself without a listener: that does not count.
async fn listens(port: u16) -> bool {
    match TcpStream::connect(("127.0.0.1", port)).await {
        Ok(stream) => stream
            .local_addr()
            .map_or(true, |local| local.port() != port),
        Err(_) => false,
    }
}

/// Fails if a process listens on `port` on 127.0.0.1.
pub async fn check_port_free(port: u16) -> Result<(), Fail> {
    if listens(port).await {
        return Err(Fail::new(format!(
            "port {port} is used by another process. Stop it or use --port"
        )));
    }
    Ok(())
}

/// Held by each test that opens a port or starts a process. A process that starts while another
/// test opens a socket can get a copy of the socket, and then the port stays in use after the
/// test closed it.
#[cfg(test)]
pub static TEST_SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[cfg(test)]
mod tests {
    use super::*;

    /// A port that was free a moment ago.
    async fn free_port() -> u16 {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind");
        listener.local_addr().expect("address").port()
    }

    #[tokio::test]
    async fn a_free_port_passes_and_a_missing_binary_fails() {
        let _serial = TEST_SERIAL.lock().await;
        let port = free_port().await;
        assert!(check_port_free(port).await.is_ok());
        let dir = std::env::temp_dir().join(format!("remote-sim-bin-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("test folder");
        let bin = dir.join("missing-driver");
        let mut driver = Driver::new(&bin, &dir, port);
        let error = driver.start_with(false).await.expect_err("no binary");
        assert!(
            error
                .msg
                .starts_with(&format!("cannot start {}: ", bin.display())),
            "{}",
            error.msg
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_driver_that_ends_at_start_fails() {
        let _serial = TEST_SERIAL.lock().await;
        let port = free_port().await;
        let dir = std::env::temp_dir().join(format!("remote-sim-end-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("test folder");
        let mut driver = Driver::new(Path::new("/usr/bin/true"), &dir, port);
        let error = driver.start().await.expect_err("ended");
        assert!(
            error.msg.starts_with("the driver ended at start: "),
            "{}",
            error.msg
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn only_a_port_with_a_listener_listens() {
        let _serial = TEST_SERIAL.lock().await;
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind");
        let port = listener.local_addr().expect("address").port();
        assert!(listens(port).await);
        drop(listener);
        assert!(!listens(port).await, "a closed port");
    }

    #[tokio::test]
    async fn a_used_port_is_not_taken_for_a_started_driver() {
        let _serial = TEST_SERIAL.lock().await;
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let dir = std::env::temp_dir().join(format!("remote-sim-port-test-{}", std::process::id()));
        let mut driver = Driver::new(Path::new("none"), &dir, port);
        let error = driver.start_with(true).await.expect_err("port used");
        assert!(
            error.to_string().contains("is used by another process"),
            "{error}"
        );
    }

    /// The process group and the state of the process `pid` from `ps`. `None` if there is no such
    /// process.
    #[cfg(unix)]
    fn ps(pid: u32) -> Option<(String, String)> {
        let out = std::process::Command::new("ps")
            .args(["-o", "pgid=,stat=", "-p", &pid.to_string()])
            .output()
            .expect("ps");
        let text = String::from_utf8_lossy(&out.stdout);
        let mut words = text.split_whitespace();
        Some((words.next()?.to_owned(), words.next()?.to_owned()))
    }

    /// True if the process `pid` is gone, or ended and waits for its parent.
    #[cfg(unix)]
    fn ended(pid: u32) -> bool {
        ps(pid).is_none_or(|(_, state)| state.starts_with('Z'))
    }

    /// A driver whose child is a program that runs until it is killed, started with the driver
    /// command, and the process id of the child.
    #[cfg(unix)]
    fn endless_driver(name: &str) -> (Driver, u32) {
        let dir = std::env::temp_dir().join(format!("remote-sim-{name}-{}", std::process::id()));
        let mut driver = Driver::new(Path::new("/usr/bin/yes"), &dir, 0);
        let child = driver
            .command(false)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("start yes");
        let pid = child.id().expect("pid");
        driver.child = Some(child);
        (driver, pid)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_child_has_its_own_process_group_and_stop_ends_it() {
        let _serial = TEST_SERIAL.lock().await;
        let (mut driver, pid) = endless_driver("group-test");
        let (group, _) = ps(pid).expect("the child runs");
        let (own, _) = ps(std::process::id()).expect("this process");
        assert_eq!(pid.to_string(), group, "the child leads its own group");
        assert_ne!(own, group, "not the group of this process");
        assert!(driver.alive());
        driver.stop().await;
        assert!(driver.child.is_none());
        assert!(ps(pid).is_none(), "stop waits for the end of the child");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_paused_child_is_stopped_resumed_and_ended() {
        let _serial = TEST_SERIAL.lock().await;
        let (mut driver, pid) = endless_driver("pause-test");
        let state = || ps(pid).expect("the child runs").1;
        assert!(driver.pause().await);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !state().starts_with('T') {
            assert!(Instant::now() < deadline, "the child is not stopped");
            sleep(Duration::from_millis(20)).await;
        }
        assert!(driver.resume().await);
        while state().starts_with('T') {
            assert!(Instant::now() < deadline, "the child does not run again");
            sleep(Duration::from_millis(20)).await;
        }
        assert!(driver.pause().await);
        // SIGTERM alone does not end a stopped process.
        assert!(
            driver.stop().await.is_some(),
            "ended by itself after SIGTERM"
        );
        assert!(ended(pid));
        assert!(!driver.pause().await, "no process");
        assert!(!driver.resume().await, "no process");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_dropped_stop_keeps_the_child_for_the_next_stop() {
        let _serial = TEST_SERIAL.lock().await;
        let (mut driver, pid) = endless_driver("stop-test");
        assert!(driver.alive());
        // No wait: the stop is polled one time and then dropped. It waits for the `kill` command
        // at its first poll.
        let cut = tokio::time::timeout(Duration::ZERO, driver.stop()).await;
        assert!(cut.is_err(), "the stop ended at its first poll");
        assert!(driver.child.is_some(), "the next stop needs the child");
        driver.stop().await;
        assert!(driver.child.is_none());
        assert!(ended(pid), "stop waits for the end of the child");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_dropped_driver_kills_the_child() {
        let _serial = TEST_SERIAL.lock().await;
        let (driver, pid) = endless_driver("drop-test");
        assert!(!ended(pid));
        drop(driver);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !ended(pid) {
            assert!(Instant::now() < deadline, "the child still runs");
            sleep(Duration::from_millis(20)).await;
        }
    }

    #[test]
    fn log_bytes_that_are_not_utf8_are_replaced() {
        assert_eq!("ab", lossy(b"ab".to_vec()));
        // A two-byte character cut after its first byte.
        assert_eq!("a\u{fffd}", lossy(b"a\xc3".to_vec()));
        assert_eq!("\u{fffd}b", lossy(b"\xa4b".to_vec()));
    }

    #[tokio::test]
    async fn the_log_is_read_from_an_offset() {
        let m = LogMark::at;
        let dir = std::env::temp_dir().join(format!("remote-sim-log-test-{}", std::process::id()));
        let _ = tokio::fs::remove_dir_all(&dir).await;
        tokio::fs::create_dir_all(&dir).await.unwrap();
        let driver = Driver::new(Path::new("none"), &dir, 0);
        assert_eq!("", driver.log_text().await.raw(), "no file");
        assert_eq!(LogMark::START, driver.log_size().await, "no file");
        tokio::fs::write(&driver.log, "ab\u{e4}cd").await.unwrap();
        assert_eq!("ab\u{e4}cd", driver.log_text().await.raw());
        assert_eq!("cd", driver.log_from(m(4)).await.raw());
        assert_eq!(
            "\u{fffd}cd",
            driver.log_from(m(3)).await.raw(),
            "cut character"
        );
        assert_eq!("", driver.log_from(m(100)).await.raw(), "after the end");
        assert_eq!(m(6), driver.log_size().await);
        tokio::fs::write(&driver.log, "ab\ncd\nef").await.unwrap();
        let lines = async |start| {
            let (text, end) = driver.log_lines(m(start)).await;
            (text.raw().to_owned(), end)
        };
        assert_eq!(("ab\ncd\n".to_owned(), m(6)), lines(0).await);
        assert_eq!(("cd\n".to_owned(), m(6)), lines(3).await);
        assert_eq!((String::new(), m(6)), lines(6).await, "no whole line");
        assert_eq!((String::new(), m(100)), lines(100).await, "after the end");
        assert_eq!(m(6), driver.line_end().await);
        let last = |log: &LogText| log.raw().lines().last().map(str::to_owned);
        assert_eq!((Some("cd".to_owned()), m(6)), driver.find_last(last).await);
        tokio::fs::remove_file(&driver.log).await.unwrap();
        assert_eq!(LogMark::START, driver.line_end().await, "no file");
        assert_eq!(
            (None, LogMark::START),
            driver.find_last(last).await,
            "no file"
        );
        tokio::fs::remove_dir_all(&dir).await.unwrap();
    }

    #[test]
    fn the_line_end_is_found_across_chunks() {
        let end = |text: &str, chunk| line_end_in(&mut std::io::Cursor::new(text), chunk).unwrap();
        assert_eq!(0, end("", 4), "empty");
        assert_eq!(0, end("abcdefghij", 4), "no newline");
        assert_eq!(1, end("\nabcdefgh", 4), "first byte");
        assert_eq!(3, end("ab\ncdefghij", 4), "in the first chunk of the file");
        assert_eq!(9, end("abcdefgh\nij", 4), "in the last chunk");
        assert_eq!(10, end("abcdefghi\n", 4), "at the end");
        assert_eq!(4, end("abc\ndefg", 4), "at a chunk border");
    }

    #[test]
    fn the_last_match_is_found_from_the_end() {
        let last = |text: &str, chunk| {
            let find = |log: &LogText| {
                log.raw()
                    .lines()
                    .rev()
                    .find(|l| l.starts_with('s'))
                    .map(str::to_owned)
            };
            let (found, end) = find_last_in(&mut std::io::Cursor::new(text), chunk, find).unwrap();
            (found, end.0)
        };
        assert_eq!((None, 0), last("", 4), "empty");
        assert_eq!(
            (None, 9),
            last("ab\ncd\nef\nsx", 4),
            "no whole line matches"
        );
        assert_eq!(
            (Some("s2".to_owned()), 12),
            last("s1\nab\ns2\ncd\n", 4),
            "last match"
        );
        assert_eq!(
            (Some("s1".to_owned()), 12),
            last("s1\nabcdefgh\n", 4),
            "found after the window grew"
        );
        // With 3 bytes, the second read starts at "s1" inside the line "abs1".
        assert_eq!(
            (None, 8),
            last("abs1\ncd\n", 3),
            "a line cut by the read part is not matched"
        );
    }

    #[test]
    fn the_found_lines_have_their_place_in_the_file() {
        let line = log::test_line("INFO", "uc_intg_denonmarantz", "[A] x");
        let text = format!("first\n{line}");
        let first_mark = |log: &LogText| log.entries().next().map(|l| l.mark());
        let (found, end) = find_last_in(&mut std::io::Cursor::new(&text), 8, first_mark).unwrap();
        assert_eq!(Some(LogMark::at(6)), found, "after the cut first line");
        assert_eq!(LogMark::at(text.len() as u64), end);
    }

    #[test]
    fn caller_filter_is_added_after_the_default() {
        let default =
            "info,uc_intg_denonmarantz=debug,denon_marantz=debug,ucr_integration::msg=debug";
        assert_eq!(default, log_filter(None));
        assert_eq!(default, log_filter(Some("")));
        assert_eq!(
            format!("{default},denon_marantz=trace"),
            log_filter(Some("denon_marantz=trace"))
        );
    }
}
