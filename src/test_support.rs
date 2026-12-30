// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! A fake receiver for the tests: a small HTTP server. It answers like a receiver of the AVR-X
//! family and records the commands that it gets. Also fake telnet, HEOS and web servers, the
//! wait helpers of the tests, see [`WAIT_LIMIT`], and [`TestDriver`], a driver of
//! `ucr-integration` for tests that talk to it as a Remote.

use crate::config_store::{DeviceConfig, IdKind, ReceiverValues};
use crate::configuration;
use denon_marantz::{Avr, HttpConfig, MissingSources, Pacing, ReceiverType, TelnetConfig};
use serde_json::json;
use std::collections::VecDeque;
use std::fmt::Debug;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::sync::{Notify, mpsc, oneshot};
use tokio::task::{AbortHandle, JoinHandle};
use ucr_integration::{IntegrationBuilder, IntegrationHandle};
use ucr_integration_testing::TestRemote;

/// Time limit of the wait-until loops of the tests: [`until`], [`until_with`] and [`until_async`].
/// Also for `timeout(WAIT_LIMIT, ..)` and `set_read_timeout(Some(WAIT_LIMIT))` where no loop is
/// needed, for each wait for a message of the test Remote of [`TestDriver::remote`], and as
/// a limit given to the code under test that the test does not expect it to reach. A loaded CI
/// machine with coverage can be many times slower than a local run. Any other limit in a
/// `timeout`, a deadline, a read timeout or an `elapsed() >` check outside an `assert` (a limit
/// that the test checks, a time given to the code under test, or a limit of a fake) has its own
/// value and a `// Own limit: <reason>` comment, see `wait_limit_tests.rs`. A time check in an
/// `assert` needs no comment.
pub const WAIT_LIMIT: Duration = Duration::from_secs(15);

/// Allocation counts for the `alloc_` tests.
pub mod alloc_count {
    /// Runs of the measured code in each test.
    pub const RUNS: u64 = 100;

    /// Mean allocations of one run, rounded up.
    #[derive(Debug, Clone, Copy)]
    pub struct Allocs {
        pub blocks: u64,
        pub bytes: u64,
    }

    /// Runs `f` once to warm up, then [`RUNS`] times. Returns the result of the last run and the
    /// mean allocations of one measured run. Each run must do the work of one real event: when `f`
    /// changes state that later runs read, change its input in each run. Only the allocations of
    /// the calling thread count, so these tests can run with the other tests.
    pub fn measure<R>(mut f: impl FnMut() -> R) -> (R, Allocs) {
        let mut result = f();
        let info = allocation_counter::measure(|| {
            for _ in 0..RUNS {
                result = f();
            }
        });
        let allocs = Allocs {
            blocks: info.count_total.div_ceil(RUNS),
            bytes: info.bytes_total.div_ceil(RUNS),
        };
        (result, allocs)
    }
}

/// How often [`until`], [`until_with`] and [`until_async`] check their condition.
const POLL: Duration = Duration::from_millis(20);

/// Wait until `cond` is true. Fails the test after [`WAIT_LIMIT`] with
/// "timed out waiting for {what}".
pub async fn until(what: &str, mut cond: impl FnMut() -> bool) {
    let end = Instant::now() + WAIT_LIMIT;
    while !cond() {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        // Poll step: the wait checks its condition again after this time.
        tokio::time::sleep(POLL).await;
    }
}

/// Like [`until`]. At the time limit, the message also has the text from `detail`, for example
/// what the test saw.
pub async fn until_with(what: &str, mut cond: impl FnMut() -> bool, detail: impl Fn() -> String) {
    let end = Instant::now() + WAIT_LIMIT;
    while !cond() {
        assert!(
            Instant::now() < end,
            "timed out waiting for {what}: {}",
            detail()
        );
        // Poll step: the wait checks its condition again after this time.
        tokio::time::sleep(POLL).await;
    }
}

/// Wait until `done` is true for the value from `read`, for a value that needs `.await`, for
/// example the answer of an actor. Returns that value. Fails the test after [`WAIT_LIMIT`]; the
/// message has the last value. A `read` that does not end is not stopped.
pub async fn until_async<T: Debug>(
    what: &str,
    mut read: impl AsyncFnMut() -> T,
    mut done: impl FnMut(&T) -> bool,
) -> T {
    let end = Instant::now() + WAIT_LIMIT;
    loop {
        let value = read().await;
        if done(&value) {
            return value;
        }
        assert!(
            Instant::now() < end,
            "timed out waiting for {what}, last value: {value:?}"
        );
        // Poll step: the wait checks its condition again after this time.
        tokio::time::sleep(POLL).await;
    }
}

/// Subscribes `remote` to the events of the entities `ids`. Fails the test when the driver
/// refuses it.
pub async fn subscribe(remote: &mut TestRemote, ids: &[&str]) {
    let answer = remote
        .request("subscribe_events", Some(json!({ "entity_ids": ids })))
        .await
        .expect("an answer");
    assert_eq!(200, answer["code"], "{answer}");
}

/// Runs `test` on a [`tokio::task::LocalSet`]: the device actors, the links and the device manager
/// run as local tasks. The test runs boxed, so a large test future does not fill the stack.
pub fn local<F: Future>(test: F) -> impl Future<Output = F::Output> {
    let test = Box::pin(test);
    async move { tokio::task::LocalSet::new().run_until(test).await }
}

/// Counts the tasks of a fake that panicked. A panic in a task ends only that task, so the fake
/// panics when it is dropped after one. A panic after the fake is dropped is not checked.
#[derive(Default)]
struct TaskPanics(AtomicUsize);

impl TaskPanics {
    /// Runs `task` as a tokio task and counts it if it panics.
    fn spawn(self: &Arc<Self>, task: impl Future<Output = ()> + Send + 'static) -> AbortHandle {
        let panics = self.clone();
        tokio::spawn(async move {
            let mut task = std::pin::pin!(task);
            std::future::poll_fn(|context| {
                catch_unwind(AssertUnwindSafe(|| task.as_mut().poll(context))).unwrap_or_else(
                    |panic| {
                        // Counted in the poll that panicked: on a current-thread runtime, no
                        // other task runs before the count.
                        panics.0.fetch_add(1, Ordering::SeqCst);
                        resume_unwind(panic)
                    },
                )
            })
            .await;
        })
        .abort_handle()
    }

    /// Panics if a task panicked. Does nothing while the thread already panics.
    fn check(&self) {
        let count = self.0.load(Ordering::SeqCst);
        assert!(
            count == 0 || std::thread::panicking(),
            "{count} task(s) of the fake panicked"
        );
    }
}

/// A driver of `ucr-integration` that runs in the background on a free local port, with the
/// metadata of `resources/driver.json`. It is not advertised with mDNS.
///
/// Tests with it run in real time: the waits of the test Remote and of the library use tokio
/// time, so with paused time they can end while real socket IO is still under way.
pub struct TestDriver {
    addr: SocketAddr,
    handle: IntegrationHandle,
    stop: oneshot::Sender<()>,
    run: JoinHandle<Result<(), ucr_integration::Error>>,
}

impl TestDriver {
    /// Starts the driver with the default settings of [`Self::start_with`].
    pub async fn start() -> Self {
        Self::start_with(|builder| builder).await
    }

    /// Starts the driver. `configure` sets a setup flow or other settings of the builder.
    ///
    /// It starts from [`configuration::builder`], with the settings of the driver.
    ///
    /// A setup has no time limit, and `configure` can set one. A valid `UC_SETUP_TIMEOUT`
    /// overrides it, so a test run must not set it. Each wait of the test Remote ends
    /// after [`WAIT_LIMIT`].
    ///
    /// The library reads its environment variables at the start: an invalid
    /// `UC_INTEGRATION_HTTP_PORT` or `UC_INTEGRATION_INTERFACE` makes the start fail, an invalid
    /// `UC_SETUP_TIMEOUT` is logged as an error and counts as not set, a valid
    /// `UC_API_MSG_TRACING` is used, and a `UC_INTEGRATION_WEBSOCKET_TOKEN` makes the test Remotes
    /// fail to connect, so a test run must not set it.
    pub async fn start_with(
        configure: impl FnOnce(IntegrationBuilder) -> IntegrationBuilder,
    ) -> Self {
        let metadata = configuration::driver_metadata().expect("valid driver.json");
        let builder = configuration::builder(metadata)
            .listen(([127, 0, 0, 1], 0))
            .mdns(false)
            .setup_timeout(Duration::ZERO);
        let integration = configure(builder).bind().await.expect("bind the driver");
        let addr = integration.local_addr();
        let handle = integration.handle();
        let (stop, stopped) = oneshot::channel::<()>();
        let run = tokio::spawn(integration.run_until(async {
            let _ = stopped.await;
        }));
        Self {
            addr,
            handle,
            stop,
            run,
        }
    }

    /// The handle of the driver, to add devices and entities.
    pub const fn handle(&self) -> &IntegrationHandle {
        &self.handle
    }

    /// A Remote that is connected and authenticated. Each of its waits for a message ends after
    /// [`WAIT_LIMIT`]. Only this helper builds a [`TestRemote`], see `wait_limit_tests.rs`.
    pub async fn remote(&self) -> TestRemote {
        TestRemote::builder(self.addr)
            .timeout(WAIT_LIMIT)
            .connect()
            .await
            .expect("connect to the driver")
    }

    /// Stops the driver and returns the result of its run. Close the Remotes first: the driver
    /// waits up to 5 s for a Remote that is still connected.
    pub async fn stop(self) -> Result<(), ucr_integration::Error> {
        let _ = self.stop.send(());
        tokio::time::timeout(WAIT_LIMIT, self.run)
            .await
            .expect("the driver stops in time")
            .expect("the driver does not panic")
    }
}

/// Holds answers of a fake back until the test releases them. A test waits for events, not for a
/// time: [`Hold::until_waiting`] ends when an answer waits.
#[derive(Clone, Default)]
pub struct Hold(Arc<HoldState>);

#[derive(Default)]
struct HoldState {
    held: AtomicBool,
    released: Notify,
    /// The answers that wait now.
    waiting: AtomicUsize,
}

impl Hold {
    /// A hold that holds answers back.
    pub fn held() -> Self {
        let hold = Self::default();
        hold.hold();
        hold
    }

    /// Returns true while the hold holds answers back.
    pub fn is_held(&self) -> bool {
        self.0.held.load(Ordering::SeqCst)
    }

    /// Hold the next answers back.
    pub fn hold(&self) {
        self.0.held.store(true, Ordering::SeqCst);
    }

    /// Let the waiting answers and the next ones go.
    pub fn release(&self) {
        self.0.held.store(false, Ordering::SeqCst);
        self.0.released.notify_waiters();
    }

    /// Wait until an answer waits. Fails after [`WAIT_LIMIT`].
    pub async fn until_waiting(&self) {
        until("an answer that waits at the hold", || {
            self.0.waiting.load(Ordering::SeqCst) > 0
        })
        .await;
    }

    /// The answers that wait now.
    pub fn waiting(&self) -> usize {
        self.0.waiting.load(Ordering::SeqCst)
    }

    /// Wait while the hold holds answers back.
    async fn pass(&self) {
        loop {
            let released = self.0.released.notified();
            tokio::pin!(released);
            released.as_mut().enable();
            if !self.0.held.load(Ordering::SeqCst) {
                return;
            }
            self.0.waiting.fetch_add(1, Ordering::SeqCst);
            released.await;
            self.0.waiting.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

/// The configuration of a Denon receiver at 127.0.0.1 with telnet, without receiver values.
pub fn test_cfg() -> DeviceConfig {
    DeviceConfig {
        id: "SERIAL0000001".into(),
        id_kind: IdKind::Serial,
        serial: None,
        mac: None,
        name: "AVR".into(),
        address: "127.0.0.1".into(),
        host: None,
        support_sound_mode: true,
        show_all_inputs: false,
        use_telnet: true,
        is_denon: true,
        is_dirac_supported: Some(true),
        signal_poll_secs: Some(0),
        volume_step: crate::config_store::VolumeStep::Half,
        receiver_type: None,
        update_method: None,
        comm_api_version: None,
        has_tuner: None,
        tuner_presets_lettered: None,
        tuner: None,
        tuner_preset_names: Vec::new(),
        network_favorite_names: Vec::new(),
        reported_subwoofers: None,
        answered_queries: denon_marantz::QuerySet::EMPTY,
        values: ReceiverValues::default(),
        missing: MissingSources::default(),
        unknown: crate::config_store::UnknownFields::default(),
    }
}

const DESCRIPTION: &[u8] = include_bytes!("test_data/description.xml");
const INFO: &[u8] =
    b"<Device_Info><CommApiVers>0301</CommApiVers><ModelName>AVC-X3700H</ModelName>\
    <DeviceZones>2</DeviceZones><MacAddress>0123456789AB</MacAddress></Device_Info>";
/// The device information without the MAC address.
const INFO_WITHOUT_MAC: &[u8] =
    b"<Device_Info><CommApiVers>0301</CommApiVers><ModelName>AVC-X3700H</ModelName>\
    <DeviceZones>2</DeviceZones></Device_Info>";
/// The answer of old receivers that have no device information, for example the AVR-3311CI.
const OLD_INFO: &[u8] = b"<html><head><title>Document Error: Data follows</title></head>\
    <body><h2>Access Error: Data follows</h2><p>Form Deviceinfo.xml is not defined</p></body></html>";
/// The answer of `AppCommand0300.xml` to the queries of the library, in its order.
const APPCOMMAND0300: &[u8] = b"<?xml version=\"1.0\" encoding=\"utf-8\" ?><rx>\
    <cmd><name>GetAudyssey</name><list>\
    <param name=\"dynamiceq\" control=\"0\"></param>\
    <param name=\"reflevoffset\" control=\"0\"></param>\
    <param name=\"dynamicvol\" control=\"0\"></param>\
    <param name=\"multeq\" control=\"0\"></param></list></cmd>\
    <cmd><name>GetVideoInfo</name><list></list></cmd>\
    <cmd><name>GetAudioInfo</name><list></list></cmd>\
    <cmd><name>GetInputSignal</name><list></list></cmd>\
    <cmd><name>GetActiveSpeaker</name><list></list></cmd></rx>";
/// The path of the commands.
const COMMAND: &str = "/goform/formiPhoneAppDirect.xml?";

/// The names of the queries of the update request, in the order of the items of the answer.
const UPDATE_NAMES: [&str; 13] = [
    "GetAllZonePowerStatus",
    "GetAutoStandby",
    "GetDimmer",
    "GetECO",
    "GetAllZoneSource",
    "GetAllZoneVolume",
    "GetAllZoneMuteStatus",
    "GetSurroundModeStatus",
    "GetRenameSource",
    "GetDeletedSource",
    "GetZoneName",
    "GetFriendlyName",
    // Tone control is off, so a bass or treble command turns it on first.
    "GetToneControl",
];

/// The answer to an `AppCommand` request: the items for the queries that the request has, in the
/// order of the request.
fn answer_for(
    request: &[u8],
    power_on: bool,
    main_source: &str,
    surround: &str,
    renamed: Option<(&str, &str)>,
) -> Vec<u8> {
    let whole =
        String::from_utf8(update_answer(power_on, main_source, surround, renamed)).expect("text");
    let request = String::from_utf8_lossy(request);
    let mut asked: Vec<(usize, usize)> = UPDATE_NAMES
        .iter()
        .enumerate()
        .filter_map(|(index, name)| request.find(&format!(">{name}<")).map(|at| (at, index)))
        .collect();
    asked.sort_unstable();
    if asked.is_empty() {
        return whole.into_bytes();
    }
    let body = &whole["<rx>".len()..whole.len() - "</rx>".len()];
    let items: Vec<&str> = body.split_inclusive("</cmd>").collect();
    let mut out = String::from("<rx>");
    for (_, index) in asked {
        out.push_str(items[index].trim());
    }
    out.push_str("</rx>");
    out.into_bytes()
}

/// The answer to the update request: the main zone is on if `power_on`. The source lists have
/// `SOURCE`, which makes zone 2 and 3 play the source of the main zone, as on an AVC-A10H. The
/// library leaves it out. They also have a source not in use with a tab in its name: the library
/// refuses to select it.
/// With `renamed`, the list of the source names also has this source (its name in the list)
/// with the name that the user gave it.
fn update_answer(
    power_on: bool,
    main_source: &str,
    surround: &str,
    renamed: Option<(&str, &str)>,
) -> Vec<u8> {
    let power = if power_on { "ON" } else { "OFF" };
    let renamed = renamed.map_or_else(String::new, |(name, rename)| {
        format!("<list><name>{name}</name><rename>{rename}</rename></list>")
    });
    format!(
        "<rx>\
        <cmd><zone1>{power}</zone1><zone2>OFF</zone2></cmd>\
        <cmd><list><listvalue><zone>Main</zone><value>60</value></listvalue>\
            <listvalue><zone>Zone2</zone><value>0</value></listvalue></list></cmd>\
        <cmd><value>2</value></cmd>\
        <cmd><mode>1</mode></cmd>\
        <cmd><zone1><source>{main_source}</source></zone1><zone2><source>CD</source></zone2></cmd>\
        <cmd><zone1><volume>-36.5</volume><limit>-10</limit></zone1>\
            <zone2><volume>--</volume><limit>OFF</limit></zone2></cmd>\
        <cmd><zone1>off</zone1><zone2>ON</zone2></cmd>\
        <cmd><surround>{surround}</surround></cmd>\
        <cmd><functionrename>\
            <list><name>SOURCE</name><rename>Source</rename></list>\
            <list><name>Media Player</name><rename>Apple TV </rename></list>\
            <list><name>CD</name><rename></rename></list>\
            <list><name>Game&#9;Box</name><rename>Game Box</rename></list>\
            {renamed}</functionrename></cmd>\
        <cmd><functiondelete>\
            <list><name>SOURCE</name><FuncName>SOURCE</FuncName><use>0</use></list>\
            <list><name>Media Player</name><FuncName>Media Player</FuncName><use>1</use></list>\
            <list><name>CD</name><FuncName>CD</FuncName><use>0</use></list>\
            <list><name>Game&#9;Box</name><FuncName>Game&#9;Box</FuncName><use>0</use></list>\
            </functiondelete></cmd>\
        <cmd><zone1>MAIN ZONE </zone1><zone2>Kitchen</zone2></cmd>\
        <cmd><friendlyname>Denon AVR</friendlyname></cmd>\
        <cmd><status>0</status><adjust>0</adjust><basslevel>0dB</basslevel>\
            <bassvalue>6</bassvalue><treblelevel>0dB</treblelevel><treblevalue>6</treblevalue></cmd>\
        </rx>"
    )
    .into_bytes()
}

/// A fake receiver.
pub struct Fake {
    port: u16,
    commands: Arc<Mutex<Vec<String>>>,
    /// How often the receiver got an `AppCommand` request.
    app_commands: Arc<AtomicUsize>,
    /// How often the receiver got an `AppCommand0300` request.
    audyssey_reads: Arc<AtomicUsize>,
    pages: Arc<Pages>,
    /// The receiver is gone from its address: it closes every connection.
    gone: Arc<AtomicBool>,
    /// The tasks that accept connections. They end when the receiver leaves.
    accepts: Vec<AbortHandle>,
    /// The panics of the tasks of the fake.
    panics: Arc<TaskPanics>,
}

/// A [`Fake`] checks the task panics when it is dropped.
impl Drop for Fake {
    fn drop(&mut self) {
        self.panics.check();
    }
}

/// The description with empty serial numbers. Each part keeps its `serialNumber` element: the
/// library chooses the part by it.
fn description_with_empty_serial() -> Vec<u8> {
    description_with_serial("")
}

/// The description with the serial number `serial` in each part. `serial` must be valid XML
/// text: it is not escaped.
fn description_with_serial(serial: &str) -> Vec<u8> {
    String::from_utf8_lossy(DESCRIPTION)
        .replace(
            "<serialNumber>XXX</serialNumber>",
            &format!("<serialNumber>{serial}</serialNumber>"),
        )
        .into_bytes()
}

/// The description with another manufacturer: the manufacturer is the only difference.
fn description_by(manufacturer: &str) -> Vec<u8> {
    String::from_utf8_lossy(DESCRIPTION)
        .replace(
            "<manufacturer>Denon</manufacturer>",
            &format!("<manufacturer>{manufacturer}</manufacturer>"),
        )
        .into_bytes()
}

impl Fake {
    /// Start a Denon receiver. The main zone is on if `power_on`.
    pub async fn start(power_on: bool) -> Self {
        Self::start_with(power_on, DESCRIPTION.to_vec(), Some(INFO)).await
    }

    /// Start a Marantz receiver. The main zone is on.
    pub async fn start_marantz() -> Self {
        Self::start_with(true, description_by("Marantz"), Some(INFO)).await
    }

    /// Start a receiver whose description names no manufacturer. The main zone is on.
    pub async fn start_without_brand() -> Self {
        Self::start_with(true, description_by(""), Some(INFO)).await
    }

    /// Start a receiver that does not give its description. The main zone is on.
    pub async fn start_without_description() -> Self {
        Self::start_with(true, Vec::new(), Some(INFO)).await
    }

    /// Start a receiver whose description has an empty serial number. The main zone is on.
    pub async fn start_with_empty_serial() -> Self {
        Self::start_with(true, description_with_empty_serial(), Some(INFO)).await
    }

    /// Start a newer receiver that gives no MAC address. The main zone is on.
    pub async fn start_without_mac() -> Self {
        Self::start_with(true, DESCRIPTION.to_vec(), Some(INFO_WITHOUT_MAC)).await
    }

    /// Start an old receiver: it has no device information, so no MAC address. The main zone is
    /// on.
    pub async fn start_old() -> Self {
        Self::start_with(true, DESCRIPTION.to_vec(), Some(OLD_INFO)).await
    }

    /// Start an old receiver whose description has an empty serial number. The main zone is on.
    pub async fn start_old_with_empty_serial() -> Self {
        Self::start_with(true, description_with_empty_serial(), Some(OLD_INFO)).await
    }

    /// Start an old receiver whose description has the serial number `serial`. The main zone is
    /// on.
    pub async fn start_old_with_serial(serial: &str) -> Self {
        Self::start_with(true, description_with_serial(serial), Some(OLD_INFO)).await
    }

    /// Start a receiver with this device information. The main zone is on.
    pub async fn start_with_info(device_info: &'static [u8]) -> Self {
        Self::start_with(true, DESCRIPTION.to_vec(), Some(device_info)).await
    }

    /// Start a receiver whose device information lists Dirac Live. The main zone is on.
    pub async fn start_with_dirac() -> Self {
        Self::start_with_info(
            b"<Device_Info><CommApiVers>0301</CommApiVers><ModelName>AVC-A10H</ModelName>\
            <DeviceZones>2</DeviceZones><MacAddress>0123456789AB</MacAddress>\
            <DeviceCapabilities><Setup><DiracLive/></Setup></DeviceCapabilities></Device_Info>",
        )
        .await
    }

    /// Start a busy receiver: it answers the device information with HTTP 500. The main zone is
    /// on.
    pub async fn start_busy() -> Self {
        Self::start_with(true, DESCRIPTION.to_vec(), None).await
    }

    async fn start_with(
        power_on: bool,
        description: Vec<u8>,
        device_info: Option<&'static [u8]>,
    ) -> Self {
        let pages = Arc::new(Pages {
            description,
            device_info,
            description_reads: AtomicUsize::new(0),
            read_delay_ms: AtomicU64::new(0),
            command_delay_ms: AtomicU64::new(0),
            audyssey_answers: AtomicUsize::new(0),
            reads: Hold::default(),
            audyssey: Hold::default(),
            main_source: Mutex::new("MPLAY"),
            renamed: Mutex::new(None),
            surround: Mutex::new("DOLBY  ATMOS"),
        });
        let (port, listeners) = bind_loopback(0, "bind the fake receiver").await;
        let commands = Arc::new(Mutex::new(Vec::new()));
        let app_commands = Arc::new(AtomicUsize::new(0));
        let audyssey_reads = Arc::new(AtomicUsize::new(0));
        let gone = Arc::new(AtomicBool::new(false));
        let panics = Arc::new(TaskPanics::default());
        let mut accepts = Vec::with_capacity(listeners.len());
        for listener in listeners {
            let (seen, asked, closed) = (commands.clone(), app_commands.clone(), gone.clone());
            let audyssey = audyssey_reads.clone();
            let pages = pages.clone();
            let tasks = panics.clone();
            let task = panics.spawn(async move {
                while let Ok((socket, _)) = listener.accept().await {
                    if closed.load(Ordering::SeqCst) {
                        continue;
                    }
                    tasks.spawn(serve(
                        socket,
                        power_on,
                        seen.clone(),
                        pages.clone(),
                        asked.clone(),
                        audyssey.clone(),
                        closed.clone(),
                    ));
                }
            });
            accepts.push(task);
        }
        Self {
            port,
            commands,
            app_commands,
            audyssey_reads,
            pages,
            gone,
            accepts,
            panics,
        }
    }

    /// The receiver leaves its address: the port is closed and open connections get no answer.
    /// No other fake gets the port as a free port, see [`LEFT_PORTS`].
    pub fn leave(&self) {
        port_left(self.port);
        self.gone.store(true, Ordering::SeqCst);
        for task in &self.accepts {
            task.abort();
        }
    }

    /// The port of the receiver.
    pub const fn port(&self) -> u16 {
        self.port
    }

    /// How often the receiver got an `AppCommand` request: the reads of the state.
    pub fn app_commands(&self) -> usize {
        self.app_commands.load(Ordering::SeqCst)
    }

    /// The hold of the answers to the reads of the state (`AppCommand`). A held read waits for
    /// [`Hold::release`], or until the client gives up.
    pub fn reads(&self) -> &Hold {
        &self.pages.reads
    }

    /// The hold of the answers to `AppCommand0300`. The start waits for them, the reads after a
    /// telnet reconnect do not.
    pub fn audyssey(&self) -> &Hold {
        &self.pages.audyssey
    }

    /// The receiver waits this long before it answers a read of the state, like a slow start.
    pub fn set_read_delay(&self, delay: Duration) {
        let ms = u64::try_from(delay.as_millis()).unwrap_or(u64::MAX);
        self.pages.read_delay_ms.store(ms, Ordering::SeqCst);
    }

    /// The receiver waits this long before it answers a command. The command is recorded after the
    /// wait, also when the client is gone.
    pub fn set_command_delay(&self, delay: Duration) {
        let ms = u64::try_from(delay.as_millis()).unwrap_or(u64::MAX);
        self.pages.command_delay_ms.store(ms, Ordering::SeqCst);
    }

    /// The receiver answers reads of the state with this main-zone source. It is `MPLAY` at the
    /// start.
    pub fn set_main_source(&self, source: &'static str) {
        *self.pages.main_source.lock().expect("lock") = source;
    }

    /// The receiver answers reads of the state with one more source in the list of the source
    /// names: the source `name`, as the list names it, with the name `rename` of the user. Valid
    /// XML text: it is not escaped.
    pub fn rename_source(&self, name: &'static str, rename: &'static str) {
        *self.pages.renamed.lock().expect("lock") = Some((name, rename));
    }

    /// The receiver answers reads of the state with this main-zone sound mode. It is
    /// `DOLBY  ATMOS` at the start.
    pub fn set_surround(&self, surround: &'static str) {
        *self.pages.surround.lock().expect("lock") = surround;
    }

    /// How often the receiver was asked for its description: once for each connect that looks the
    /// receiver up.
    pub fn description_reads(&self) -> usize {
        self.pages.description_reads.load(Ordering::SeqCst)
    }

    /// How often the receiver got an `AppCommand0300` request: the reads of Audyssey and the
    /// signal.
    pub fn audyssey_reads(&self) -> usize {
        self.audyssey_reads.load(Ordering::SeqCst)
    }

    /// How often an `AppCommand0300` request was answered. The answer comes 400 ms after the
    /// request.
    pub fn audyssey_answers(&self) -> usize {
        self.pages.audyssey_answers.load(Ordering::SeqCst)
    }

    /// The commands that the receiver got, as they are in the path: a space is `%20`. A command
    /// that waits for [`Fake::set_command_delay`] is not in the list yet.
    pub fn commands(&self) -> Vec<String> {
        self.commands.lock().expect("lock").clone()
    }

    /// An `Avr` that talks to this receiver over HTTP, with the state read once. Telnet is not
    /// connected, so the commands go over HTTP.
    pub async fn avr(&self) -> Avr {
        let avr = Avr::builder("127.0.0.1")
            .http_config(quick_http())
            .probes(&[(ReceiverType::AvrX, self.port)])
            .description_port(self.port)
            .follow_up_read(None)
            .connect()
            .await
            .expect("connect to the fake receiver");
        #[expect(clippy::disallowed_methods, reason = "no probe runs in the test")]
        avr.update().await.expect("read the fake receiver");
        avr
    }
}

/// The ports that must stay closed: the ports of the fakes that left, see [`Fake::leave`] and
/// [`FakeTelnet::leave`], and the ports of [`refused_port`]. Their tests expect that such a port
/// refuses each connect. A test that runs at the same time must not get one of them for its own
/// fake, so [`plain_listener`] and [`closed_port`] skip them.
static LEFT_PORTS: Mutex<Vec<u16>> = Mutex::new(Vec::new());

/// `port` must stay closed: no fake gets it as a free port after this.
fn port_left(port: u16) {
    LEFT_PORTS.lock().expect("lock").push(port);
}

/// A fake may start on `port` when it is given a free port: the port is not in [`LEFT_PORTS`],
/// and it does not end in 443. The library uses HTTPS for a web interface port that ends in 443,
/// and the fakes speak plain HTTP.
fn may_start_on(port: u16) -> bool {
    port % 1000 != 443 && !must_stay_closed(port)
}

/// If `port` is in [`LEFT_PORTS`].
fn must_stay_closed(port: u16) -> bool {
    LEFT_PORTS.lock().expect("lock").contains(&port)
}

/// A socket that is bound to a free port of `ip` and does not listen, and its port, see
/// [`may_start_on`]. No connect to the port succeeds, and no other test can take the port while
/// the socket lives.
fn free_port(ip: IpAddr) -> (TcpSocket, u16) {
    // A skipped socket whose port ends in 443 is held until the end, so that the next bind gets
    // another port. It does not listen: no connect to it succeeds.
    #[expect(
        clippy::collection_is_never_read,
        reason = "keeps the skipped ports bound"
    )]
    let mut skipped = Vec::new();
    loop {
        let socket = if ip.is_ipv4() {
            TcpSocket::new_v4()
        } else {
            TcpSocket::new_v6()
        }
        .expect("socket");
        socket.bind((ip, 0).into()).expect("bind");
        let port = socket.local_addr().expect("address").port();
        if may_start_on(port) {
            return (socket, port);
        }
        // A port of `LEFT_PORTS` is not held: its test expects that nothing is bound to it. It
        // is bound only until the check above.
        if !must_stay_closed(port) {
            skipped.push(socket);
        }
    }
}

/// A listener on a free port of `ip` and its port, see [`may_start_on`].
pub async fn plain_listener(ip: &str) -> (TcpListener, u16) {
    let (socket, port) = free_port(ip.parse().expect("an IP address"));
    // As `TcpListener::bind` does on Unix: a later listener can bind the port while connections
    // of this one are still closing. On Windows, a socket with this option can bind a port that
    // is in use, so it is not set there.
    #[cfg(not(windows))]
    socket.set_reuseaddr(true).expect("reuse the address");
    (socket.listen(1024).expect("listen"), port)
}

/// A free loopback port where no connect succeeds, and its socket, see [`free_port`]. Linux
/// refuses the connect. macOS does not answer it, so the connect ends at the time limit of the
/// client. Use [`refused_port`] for a test that needs a refused connect.
pub fn closed_port() -> (TcpSocket, u16) {
    free_port(IpAddr::V4(Ipv4Addr::LOCALHOST))
}

/// A free loopback port that refuses each connect: nothing is bound to it, and no fake gets it
/// as a free port, see [`LEFT_PORTS`].
pub async fn refused_port() -> u16 {
    let (listener, port) = plain_listener("127.0.0.1").await;
    port_left(port);
    drop(listener);
    port
}

/// Listeners on the IPv4 loopback address and, if the system has it, on the IPv6 one, with the same
/// port. Port 0 picks a free port, see [`plain_listener`]. A connect to `localhost` then works at
/// once on every system: Windows tries `::1` first and waits about 2 seconds when nothing listens
/// there.
async fn bind_loopback(port: u16, what: &str) -> (u16, Vec<TcpListener>) {
    let (v4, port) = if port == 0 {
        plain_listener("127.0.0.1").await
    } else {
        let v4 = TcpListener::bind(("127.0.0.1", port)).await.expect(what);
        let port = v4.local_addr().expect("address").port();
        (v4, port)
    };
    let mut listeners = vec![v4];
    if let Ok(v6) = TcpListener::bind(("::1", port)).await {
        listeners.push(v6);
    }
    (port, listeners)
}

/// What differs between the fake receivers.
struct Pages {
    /// Empty: the description is not found.
    description: Vec<u8>,
    /// `None`: the device information is answered with HTTP 500.
    device_info: Option<&'static [u8]>,
    /// How often the description was asked for.
    description_reads: AtomicUsize,
    /// Wait before the answer to a read of the state, in milliseconds.
    read_delay_ms: AtomicU64,
    /// Wait before the answer to a command, in milliseconds.
    command_delay_ms: AtomicU64,
    /// How often an `AppCommand0300` request was answered.
    audyssey_answers: AtomicUsize,
    /// Holds the answers to the reads of the state back, see [`Fake::reads`].
    reads: Hold,
    /// Holds the answers to `AppCommand0300` back, see [`Fake::audyssey`].
    audyssey: Hold,
    /// The main-zone source in the answer to a read of the state.
    main_source: Mutex<&'static str>,
    /// A source and the name that the user gave it, in the answer to a read of the state, see
    /// [`Fake::rename_source`].
    renamed: Mutex<Option<(&'static str, &'static str)>>,
    /// The main-zone sound mode in the answer to a read of the state.
    surround: Mutex<&'static str>,
}

async fn serve(
    mut socket: TcpStream,
    power_on: bool,
    commands: Arc<Mutex<Vec<String>>>,
    pages: Arc<Pages>,
    app_commands: Arc<AtomicUsize>,
    audyssey_reads: Arc<AtomicUsize>,
    gone: Arc<AtomicBool>,
) {
    let mut buffer = Vec::new();
    while let Some((method, path, body_length)) = read_head(&mut socket, &mut buffer).await {
        if gone.load(Ordering::SeqCst) {
            return;
        }
        let mut body = vec![0_u8; body_length];
        let have = buffer.len().min(body_length);
        body[..have].copy_from_slice(&buffer[..have]);
        buffer.drain(..have);
        if have < body_length && socket.read_exact(&mut body[have..]).await.is_err() {
            return;
        }
        if pages.device_info.is_none() && path == "/goform/Deviceinfo.xml" {
            let busy = "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\n\r\n";
            if socket.write_all(busy.as_bytes()).await.is_err() {
                return;
            }
            continue;
        }
        let answer: Option<Vec<u8>> = match (method.as_str(), path.as_str()) {
            ("GET", "/goform/Deviceinfo.xml") => pages.device_info.map(<[u8]>::to_vec),
            ("GET", "/description.xml") if !pages.description.is_empty() => {
                pages.description_reads.fetch_add(1, Ordering::SeqCst);
                Some(pages.description.clone())
            }
            ("GET", path) if path.starts_with(COMMAND) => {
                let delay = pages.command_delay_ms.load(Ordering::SeqCst);
                if delay > 0 {
                    // Fake delay: a slow answer to a command, set by the test.
                    tokio::time::sleep(Duration::from_millis(delay)).await;
                }
                commands
                    .lock()
                    .expect("lock")
                    .push(path[COMMAND.len()..].to_owned());
                Some(Vec::new())
            }
            ("POST", "/goform/AppCommand.xml") => {
                app_commands.fetch_add(1, Ordering::SeqCst);
                pages.reads.pass().await;
                let delay = pages.read_delay_ms.load(Ordering::SeqCst);
                if delay > 0 {
                    // Fake delay: a slow read of the state, set by the test.
                    tokio::time::sleep(Duration::from_millis(delay)).await;
                }
                let source = *pages.main_source.lock().expect("lock");
                let surround = *pages.surround.lock().expect("lock");
                let renamed = *pages.renamed.lock().expect("lock");
                Some(answer_for(&body, power_on, source, surround, renamed))
            }
            // Every receiver that is read with `AppCommand` is asked. A receiver with Dirac Live
            // answers the Audyssey values blank.
            ("POST", "/goform/AppCommand0300.xml") => {
                audyssey_reads.fetch_add(1, Ordering::SeqCst);
                pages.audyssey.pass().await;
                // Fake delay: it answers late, like a busy receiver: after the telnet answers of
                // the start.
                tokio::time::sleep(Duration::from_millis(400)).await;
                pages.audyssey_answers.fetch_add(1, Ordering::SeqCst);
                Some(APPCOMMAND0300.to_vec())
            }
            _ => None,
        };
        let head = answer.as_ref().map_or_else(
            || "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_owned(),
            |body| {
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/xml\r\nContent-Length: {}\r\n\r\n",
                    body.len()
                )
            },
        );
        if socket.write_all(head.as_bytes()).await.is_err()
            || socket
                .write_all(answer.as_deref().unwrap_or_default())
                .await
                .is_err()
        {
            return;
        }
    }
}

/// Read the head of a request. Returns the method, the path and the length of the body. The
/// start of the body stays in the buffer.
async fn read_head(
    socket: &mut TcpStream,
    buffer: &mut Vec<u8>,
) -> Option<(String, String, usize)> {
    let end = loop {
        if let Some(at) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
            break at + 4;
        }
        let mut chunk = [0_u8; 1024];
        let read = socket.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read]);
    };
    let head = String::from_utf8_lossy(&buffer[..end]).into_owned();
    buffer.drain(..end);
    let mut lines = head.lines();
    let mut first = lines.next()?.split(' ');
    let (method, path) = (first.next()?.to_owned(), first.next()?.to_owned());
    let length = lines
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.trim().parse().ok())
        .unwrap_or(0);
    Some((method, path, length))
}

/// A fake web interface (port 11080 of a receiver). It answers every page with one status and
/// records the paths. `start_slow` answers after a delay, `start_slow_after` only for later
/// requests of one page. `start_held_after` holds later requests of one page at a [`Hold`].
pub struct FakeWeb {
    port: u16,
    paths: Arc<Mutex<Vec<String>>>,
    /// The panics of the tasks of the fake.
    panics: Arc<TaskPanics>,
}

/// A [`FakeWeb`] checks the task panics when it is dropped.
impl Drop for FakeWeb {
    fn drop(&mut self) {
        self.panics.check();
    }
}

impl FakeWeb {
    pub async fn start(status: u16) -> Self {
        Self::start_slow(status, Duration::ZERO).await
    }

    /// A web interface that refuses the connection.
    pub async fn closed() -> Self {
        Self {
            port: refused_port().await,
            paths: Arc::default(),
            panics: Arc::default(),
        }
    }

    pub async fn start_slow(status: u16, delay: Duration) -> Self {
        Self::start_slow_after(status, delay, None).await
    }

    /// With `slow_after` = `Some((page, fast))`: answers the first `fast` requests of `page` at
    /// once, its later requests after `delay` and other pages at once. With `None`: answers all
    /// requests after `delay`.
    pub async fn start_slow_after(
        status: u16,
        delay: Duration,
        slow_after: Option<(&'static str, usize)>,
    ) -> Self {
        Self::serve(status, Slow::Delay(delay), slow_after).await
    }

    /// Answers the first `fast` requests of `page` and other pages at once. Its later requests
    /// wait at `hold` before the answer.
    pub async fn start_held_after(
        status: u16,
        hold: Hold,
        page: &'static str,
        fast: usize,
    ) -> Self {
        Self::serve(status, Slow::Hold(hold), Some((page, fast))).await
    }

    async fn serve(
        status: u16,
        slow_wait: Slow,
        slow_after: Option<(&'static str, usize)>,
    ) -> Self {
        let (listener, port) = plain_listener("127.0.0.1").await;
        let paths = Arc::new(Mutex::new(Vec::new()));
        let seen = paths.clone();
        let page_requests = Arc::new(AtomicUsize::new(0));
        let panics = Arc::new(TaskPanics::default());
        let tasks = panics.clone();
        panics.spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let seen = seen.clone();
                let page_requests = page_requests.clone();
                let slow_wait = slow_wait.clone();
                tasks.spawn(async move {
                    let mut buffer = Vec::new();
                    while let Some((_, path, _)) = read_head(&mut socket, &mut buffer).await {
                        let slow = match slow_after {
                            None => true,
                            Some((page, fast)) => {
                                page == path && page_requests.fetch_add(1, Ordering::SeqCst) >= fast
                            }
                        };
                        seen.lock().expect("lock").push(path);
                        if slow {
                            match &slow_wait {
                                Slow::Delay(delay) if !delay.is_zero() => {
                                    // Fake delay: a slow page, set by the test.
                                    tokio::time::sleep(*delay).await;
                                }
                                Slow::Delay(_) => {}
                                Slow::Hold(hold) => hold.pass().await,
                            }
                        }
                        let head = format!("HTTP/1.1 {status} X\r\nContent-Length: 0\r\n\r\n");
                        if socket.write_all(head.as_bytes()).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        Self {
            port,
            paths,
            panics,
        }
    }

    pub const fn port(&self) -> u16 {
        self.port
    }

    /// How often a page was asked for.
    pub fn requests(&self, path: &str) -> usize {
        self.paths
            .lock()
            .expect("lock")
            .iter()
            .filter(|p| *p == path)
            .count()
    }
}

/// How [`FakeWeb`] waits before a slow answer.
#[derive(Clone)]
enum Slow {
    Delay(Duration),
    Hold(Hold),
}

impl Fake {
    /// An `Avr` for this receiver and a web interface on another port, with long timeouts. The
    /// state is not read.
    pub async fn avr_with_web(&self, web: &FakeWeb) -> Avr {
        Avr::builder("127.0.0.1")
            .http_config(patient_http())
            .web_interface_config(patient_http())
            .web_interface_port(web.port)
            .probes(&[(ReceiverType::AvrX, self.port)])
            .description_port(self.port)
            .follow_up_read(None)
            .connect()
            .await
            .expect("connect to the fake receiver")
    }
}

/// Short timeouts and no pacing, so that the tests are quick.
pub fn quick_http() -> HttpConfig {
    let mut config = HttpConfig::default();
    config.connect_timeout = Duration::from_millis(500);
    config.request_timeout = Duration::from_millis(500);
    config.pacing = Pacing::Fixed {
        interval: Duration::ZERO,
    };
    config
}

/// [`quick_http`] with long timeouts, for tests where every request gets an answer. A short
/// timeout can end a request on a busy machine, and the test then counts fewer requests.
pub fn patient_http() -> HttpConfig {
    let mut config = quick_http();
    config.connect_timeout = Duration::from_secs(30);
    config.request_timeout = Duration::from_secs(30);
    config
}

/// The settings for a web interface port that refuses the connection. Windows reports a refused
/// connection only after about 2 seconds.
pub fn refused_web_http() -> HttpConfig {
    let mut config = quick_http();
    if cfg!(windows) {
        config.connect_timeout = crate::device::discovery::WEB_CONNECT_TIMEOUT;
        config.request_timeout = Duration::from_secs(5);
    }
    config
}

/// [`quick_http`] with the request timeout `timeout`.
pub fn quick_http_with_timeout(timeout: Duration) -> HttpConfig {
    let mut config = quick_http();
    config.request_timeout = timeout;
    config
}

/// The lines of the fake telnet port for a line of the client.
type Answers = Arc<dyn Fn(&str) -> Vec<String> + Send + Sync>;

/// What the fake telnet port does on request of a test.
enum Control {
    Send(String),
    Close,
}

/// A fake telnet port of a receiver. It answers queries as the test says, sends lines and closes
/// the connection on request, and records what the client sends.
pub struct FakeTelnet {
    pub port: u16,
    received: Arc<Mutex<Vec<String>>>,
    /// The newest connection. `send` and `close` act on it.
    control: Arc<Mutex<Option<mpsc::UnboundedSender<Control>>>>,
    /// The older connections. They stay open: a receiver allows several connections.
    older: Arc<Mutex<Vec<mpsc::UnboundedSender<Control>>>>,
    /// How the client opened and closed its connections.
    closes: Arc<Closes>,
    /// The connections that are open now.
    open: Arc<AtomicUsize>,
    /// The lines whose answers wait, see [`FakeTelnet::hold_after`].
    holds: Holds,
    /// New connections are closed at once.
    gone: Arc<AtomicBool>,
    /// The tasks that accept connections. They end when the receiver leaves.
    accepts: Vec<AbortHandle>,
    /// The panics of the tasks of the fake.
    panics: Arc<TaskPanics>,
}

/// A [`FakeTelnet`] checks the task panics when it is dropped.
impl Drop for FakeTelnet {
    fn drop(&mut self) {
        self.panics.check();
    }
}

impl FakeTelnet {
    /// Start the port. `answers` gives the lines for a line of the client.
    pub async fn start(answers: impl Fn(&str) -> Vec<String> + Send + Sync + 'static) -> Self {
        Self::start_at(0, answers).await
    }

    /// As [`FakeTelnet::start`], on `port`. 0 picks a free port.
    pub async fn start_at(
        port: u16,
        answers: impl Fn(&str) -> Vec<String> + Send + Sync + 'static,
    ) -> Self {
        let (port, listeners) = bind_loopback(port, "bind the fake telnet port").await;
        let received = Arc::new(Mutex::new(Vec::new()));
        let control = Arc::new(Mutex::new(None));
        let older = Arc::new(Mutex::new(Vec::new()));
        let closes = Arc::new(Closes::default());
        let open = Arc::new(AtomicUsize::new(0));
        let gone = Arc::new(AtomicBool::new(false));
        let holds: Holds = Arc::default();
        let answers: Answers = Arc::new(answers);
        let panics = Arc::new(TaskPanics::default());
        let mut accepts = Vec::with_capacity(listeners.len());
        for listener in listeners {
            let (seen, slot, counts) = (received.clone(), control.clone(), closes.clone());
            let (kept, open, held) = (older.clone(), open.clone(), holds.clone());
            let (left, answers) = (gone.clone(), answers.clone());
            let tasks = panics.clone();
            let task = panics.spawn(async move {
                while let Ok((socket, _)) = listener.accept().await {
                    if left.load(Ordering::SeqCst) {
                        counts.refused.fetch_add(1, Ordering::SeqCst);
                        continue;
                    }
                    counts.accepted.fetch_add(1, Ordering::SeqCst);
                    let (tx, rx) = mpsc::unbounded_channel();
                    let own = tx.clone();
                    let old = slot.lock().expect("lock").replace(tx);
                    if let Some(old) = old {
                        kept.lock().expect("lock").push(old);
                    }
                    open.fetch_add(1, Ordering::SeqCst);
                    let link = Link {
                        answers: answers.clone(),
                        received: seen.clone(),
                        holds: held.clone(),
                        own,
                        closes: counts.clone(),
                        panics: tasks.clone(),
                    };
                    let serve = serve_telnet(socket, link, rx);
                    let open = open.clone();
                    tasks.spawn(async move {
                        serve.await;
                        open.fetch_sub(1, Ordering::SeqCst);
                    });
                }
            });
            accepts.push(task);
        }
        Self {
            port,
            received,
            control,
            older,
            closes,
            open,
            holds,
            gone,
            accepts,
            panics,
        }
    }

    /// Hold the answers to `line` back once the client sent `after`, on all connections, until
    /// the returned hold is released. The line counts as received at once.
    pub fn hold_after(&self, after: &'static str, line: &'static str) -> Hold {
        let hold = Hold::held();
        self.holds.lock().expect("lock").push(TelnetHold {
            after,
            line,
            hold: hold.clone(),
        });
        hold
    }

    /// Close the connection and the port. No other fake gets the port as a free port, see
    /// [`LEFT_PORTS`].
    pub fn leave(&self) {
        port_left(self.port);
        self.gone.store(true, Ordering::SeqCst);
        for task in &self.accepts {
            task.abort();
        }
        for old in self.older.lock().expect("lock").drain(..) {
            let _ = old.send(Control::Close);
        }
        self.close();
    }

    /// The lines that the client sent, in order.
    pub fn received(&self) -> Vec<String> {
        self.received.lock().expect("lock").clone()
    }

    /// How often the client sent this line.
    pub fn count(&self, line: &str) -> usize {
        self.received().iter().filter(|l| *l == line).count()
    }

    /// Close new connections at once while `on`.
    pub fn refuse(&self, on: bool) {
        self.gone.store(on, Ordering::SeqCst);
    }

    /// How many connections the fake accepted and served.
    pub fn connections(&self) -> usize {
        self.closes.accepted.load(Ordering::SeqCst)
    }

    /// How many connections the fake closed at once, see [`FakeTelnet::refuse`].
    pub fn refused(&self) -> usize {
        self.closes.refused.load(Ordering::SeqCst)
    }

    /// How many connections the client closed gracefully: it closed its side and still read
    /// what the fake sent after that.
    pub fn graceful_closes(&self) -> usize {
        self.closes.graceful.load(Ordering::SeqCst)
    }

    /// How many connections the client ended in another way, for example with a reset, or with
    /// a socket that it dropped without a wait. A close by the fake does not count.
    pub fn other_closes(&self) -> usize {
        self.closes.other.load(Ordering::SeqCst)
    }

    /// The number of connections that are open now.
    pub fn open_connections(&self) -> usize {
        self.open.load(Ordering::SeqCst)
    }

    /// Send a line to the client, like an event of the receiver.
    pub fn send(&self, line: &str) {
        self.tell(Control::Send(format!("{line}\r")));
    }

    /// Close the connection.
    pub fn close(&self) {
        self.tell(Control::Close);
    }

    fn tell(&self, control: Control) {
        if let Some(tx) = self.control.lock().expect("lock").as_ref() {
            let _ = tx.send(control);
        }
    }
}

/// Answers that wait, see [`FakeTelnet::hold_after`].
struct TelnetHold {
    after: &'static str,
    line: &'static str,
    hold: Hold,
}

/// The answers that wait.
type Holds = Arc<Mutex<Vec<TelnetHold>>>;

/// What one telnet connection of the fake uses.
struct Link {
    answers: Answers,
    received: Arc<Mutex<Vec<String>>>,
    holds: Holds,
    /// The control of this connection: held answers go out through it.
    own: mpsc::UnboundedSender<Control>,
    closes: Arc<Closes>,
    /// The panics of the tasks of the fake: a held answer goes out in its own task.
    panics: Arc<TaskPanics>,
}

async fn serve_telnet(
    socket: TcpStream,
    fake: Link,
    mut control: mpsc::UnboundedReceiver<Control>,
) {
    let Link {
        answers,
        received,
        holds,
        own,
        closes,
        panics,
    } = fake;
    let (mut reader, mut writer) = socket.into_split();
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 1024];
    loop {
        tokio::select! {
            read = reader.read(&mut chunk) => {
                let Ok(read) = read else {
                    closes.other.fetch_add(1, Ordering::SeqCst);
                    return;
                };
                if read == 0 {
                    let count = if still_reads(&mut writer).await {
                        &closes.graceful
                    } else {
                        &closes.other
                    };
                    count.fetch_add(1, Ordering::SeqCst);
                    return;
                }
                buffer.extend_from_slice(&chunk[..read]);
                while let Some(line) = take_line(&mut buffer) {
                    let hold = holds
                        .lock()
                        .expect("lock")
                        .iter()
                        .find(|h| h.line == line && received.lock().expect("lock").iter().any(|l| l == h.after))
                        .map(|h| h.hold.clone())
                        .filter(Hold::is_held);
                    if let Some(hold) = hold {
                        let (lines, own) = (answers(&line), own.clone());
                        panics.spawn(async move {
                            hold.pass().await;
                            for answer in lines {
                                let _ = own.send(Control::Send(format!("{answer}\r")));
                            }
                        });
                        received.lock().expect("lock").push(line);
                        continue;
                    }
                    for answer in answers(&line) {
                        if writer.write_all(format!("{answer}\r").as_bytes()).await.is_err() {
                            closes.other.fetch_add(1, Ordering::SeqCst);
                            return;
                        }
                    }
                    received.lock().expect("lock").push(line);
                }
            }
            order = control.recv() => match order {
                Some(Control::Send(text)) => {
                    if writer.write_all(text.as_bytes()).await.is_err() {
                        closes.other.fetch_add(1, Ordering::SeqCst);
                        return;
                    }
                }
                Some(Control::Close) => {
                    close_gracefully(reader, writer, &mut buffer, &received).await;
                    return;
                }
                None => return,
            },
        }
    }
}

/// Close like a receiver does: the end of the stream comes after the lines that were sent. A
/// socket that is dropped with unread data sends a reset, and on some systems the client then
/// loses lines that it has not read yet. So this shuts down the write side and records the lines
/// that the client still sends, until the client closes or [`DRAIN_WAIT`] passes.
async fn close_gracefully(
    mut reader: OwnedReadHalf,
    mut writer: OwnedWriteHalf,
    buffer: &mut Vec<u8>,
    received: &Mutex<Vec<String>>,
) {
    let mut chunk = [0_u8; 1024];
    // Own limit: how long the fake drains, not a wait of a test.
    let _ = tokio::time::timeout(DRAIN_WAIT, async {
        if writer.shutdown().await.is_err() {
            return;
        }
        while let Ok(read @ 1..) = reader.read(&mut chunk).await {
            buffer.extend_from_slice(&chunk[..read]);
            while let Some(line) = take_line(buffer) {
                received.lock().expect("lock").push(line);
            }
        }
    })
    .await;
}

/// Removes the next line that ends with `\r` from `buffer` and returns it trimmed. Empty lines are
/// skipped. `None` when `buffer` has no full line left.
fn take_line(buffer: &mut Vec<u8>) -> Option<String> {
    while let Some(end) = buffer.iter().position(|b| *b == b'\r') {
        let line = String::from_utf8_lossy(&buffer[..end]).trim().to_owned();
        buffer.drain(..=end);
        if !line.is_empty() {
            return Some(line);
        }
    }
    None
}

/// How long [`close_gracefully`] waits for the client to close.
const DRAIN_WAIT: Duration = Duration::from_secs(1);

/// The settings of the library for a test: the fake receiver and a fast telnet connection.
/// `http_port` is also the web interface probe port: take it from [`plain_listener`] or a fake.
pub fn test_builder(
    http_port: u16,
    telnet_port: u16,
    builder: denon_marantz::AvrBuilder,
) -> denon_marantz::AvrBuilder {
    test_builder_with(http_port, test_telnet_config(telnet_port), builder)
}

/// The fast telnet settings of [`test_builder`].
pub fn test_telnet_config(telnet_port: u16) -> TelnetConfig {
    let mut telnet_config = TelnetConfig::default();
    telnet_config.port = telnet_port;
    telnet_config.connect_timeout = Duration::from_millis(500);
    telnet_config.reconnect_min = Duration::from_millis(100);
    telnet_config.reconnect_max = Duration::from_millis(300);
    telnet_config.command_interval = Duration::from_millis(5);
    telnet_config.query_interval = Duration::from_millis(5);
    telnet_config.query_quiet = Duration::from_millis(5);
    // The fakes answer at once. A query that a fake leaves out does not slow the test.
    telnet_config.answer_quiet = Duration::from_millis(300);
    telnet_config
}

/// As [`test_builder`], with these telnet settings.
pub fn test_builder_with(
    http_port: u16,
    telnet_config: TelnetConfig,
    builder: denon_marantz::AvrBuilder,
) -> denon_marantz::AvrBuilder {
    builder
        .http_config(quick_http())
        .web_interface_config(quick_http())
        .probes(&[(ReceiverType::AvrX, http_port)])
        .description_port(http_port)
        // The fake answers the pages of the web interface with 404. The port is found as on a
        // receiver.
        .web_interface_probe_ports(&[http_port])
        .telnet_config(telnet_config)
        .heos_config(
            crate::device::heos::TEST_HEOS
                .with(std::cell::Cell::get)
                .unwrap_or_default(),
        )
        .heos_retry(Some(crate::device::heos::test_heos_retry()))
        .follow_up_read(None)
}

/// What the fake HEOS player plays.
#[derive(Debug, Clone)]
pub struct HeosItem {
    /// `play`, `pause` or `stop`.
    pub state: &'static str,
    /// `song` or `station`.
    pub kind: &'static str,
    pub song: &'static str,
    pub station: &'static str,
    pub artist: &'static str,
    pub album: &'static str,
    pub image_url: &'static str,
    /// HEOS source id: 3 is `TuneIn`, 1024 is local music.
    pub sid: u32,
}

impl HeosItem {
    /// A song that plays.
    pub const fn song() -> Self {
        Self {
            state: "play",
            kind: "song",
            song: "A Song",
            station: "",
            artist: "An Artist",
            album: "An Album",
            image_url: "http://127.0.0.1/cover.jpg",
            sid: 1024,
        }
    }

    /// A `TuneIn` station that plays. It cannot pause, skip or go back.
    pub const fn station() -> Self {
        Self {
            state: "play",
            kind: "station",
            song: "A Stream",
            station: "A Station",
            artist: "",
            album: "",
            image_url: "",
            sid: 3,
        }
    }
}

/// The player id of the fake HEOS player.
pub const HEOS_PID: i64 = 7;
/// The version of the HEOS player of the fake.
pub const HEOS_VERSION: &str = "3.1";

/// A fake HEOS port of a receiver. Its one player has the address `ip`. It answers the reads with
/// `item`, answers commands with success and records the command lines.
pub struct FakeHeos {
    pub port: u16,
    item: Arc<Mutex<HeosItem>>,
    received: Arc<Mutex<Vec<String>>>,
    events: tokio::sync::broadcast::Sender<String>,
    /// Commands that change the play state get no answer.
    hang: Arc<AtomicBool>,
    /// The address of the player.
    ip: Arc<Mutex<&'static str>>,
    /// Holds the answer to `player/get_players` back, see [`FakeHeos::players`].
    players: Hold,
    /// How the client opened and closed its connections.
    closes: Arc<Closes>,
    /// The error ids of the commands that still fail, in order, see [`FakeHeos::fail_commands`].
    fails: Arc<Mutex<VecDeque<i32>>>,
    /// The panics of the tasks of the fake.
    panics: Arc<TaskPanics>,
}

/// A [`FakeHeos`] checks the task panics when it is dropped.
impl Drop for FakeHeos {
    fn drop(&mut self) {
        self.panics.check();
    }
}

/// How the client opened and closed the connections of a [`FakeTelnet`] or a [`FakeHeos`].
#[derive(Default)]
struct Closes {
    /// The connections that the client opened.
    accepted: AtomicUsize,
    /// The client closed its side and still read, as a close that waits for the device does.
    graceful: AtomicUsize,
    /// A reset, or a socket that the client dropped at once.
    other: AtomicUsize,
    /// The connections that the fake closed at once, see [`FakeTelnet::refuse`].
    refused: AtomicUsize,
}

impl FakeHeos {
    pub async fn start(ip: &'static str, item: HeosItem) -> Self {
        let (listener, port) = plain_listener("127.0.0.1").await;
        let item = Arc::new(Mutex::new(item));
        let received = Arc::new(Mutex::new(Vec::new()));
        let events = tokio::sync::broadcast::Sender::new(16);
        let hang = Arc::new(AtomicBool::new(false));
        let ip = Arc::new(Mutex::new(ip));
        let players = Hold::default();
        let closes = Arc::new(Closes::default());
        let (state, seen, sender) = (item.clone(), received.clone(), events.clone());
        let (silent, address, list) = (hang.clone(), ip.clone(), players.clone());
        let counts = closes.clone();
        let fails = Arc::new(Mutex::new(VecDeque::new()));
        let failing = fails.clone();
        let panics = Arc::new(TaskPanics::default());
        let tasks = panics.clone();
        panics.spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                counts.accepted.fetch_add(1, Ordering::SeqCst);
                let fake = HeosLink {
                    ip: address.clone(),
                    item: state.clone(),
                    received: seen.clone(),
                    events: sender.clone(),
                    hang: silent.clone(),
                    players: list.clone(),
                    closes: counts.clone(),
                    fails: failing.clone(),
                };
                tasks.spawn(serve_heos(socket, fake));
            }
        });
        Self {
            port,
            item,
            received,
            events,
            hang,
            ip,
            players,
            closes,
            fails,
            panics,
        }
    }

    /// The next `count` commands that set a value or skip (`player/set_...`, `player/play_...`)
    /// get a fail answer with the error id `eid`. 13 and 16 are the busy answers.
    pub fn fail_commands(&self, count: usize, eid: i32) {
        *self.fails.lock().expect("lock") = std::iter::repeat_n(eid, count).collect();
    }

    /// As [`FakeHeos::fail_commands`], with one error id for each command, in order.
    pub fn fail_commands_in_order(&self, eids: &[i32]) {
        *self.fails.lock().expect("lock") = eids.iter().copied().collect();
    }

    /// How many connections the client opened.
    pub fn connections(&self) -> usize {
        self.closes.accepted.load(Ordering::SeqCst)
    }

    /// How many connections the client closed gracefully: it closed its side and still read
    /// what the fake sent after that.
    pub fn graceful_closes(&self) -> usize {
        self.closes.graceful.load(Ordering::SeqCst)
    }

    /// How many connections the client ended in another way, for example with a reset, or with
    /// a socket that it dropped without a wait.
    pub fn other_closes(&self) -> usize {
        self.closes.other.load(Ordering::SeqCst)
    }

    /// The hold of the answer to `player/get_players`. The client finds the player, and with it
    /// the HEOS version, only after the release.
    pub const fn players(&self) -> &Hold {
        &self.players
    }

    /// Give the player another address, and tell the client that the players changed.
    pub fn move_player(&self, ip: &'static str) {
        *self.ip.lock().expect("lock") = ip;
        let _ = self
            .events
            .send(r#"{"heos": {"command": "event/players_changed", "message": ""}}"#.to_owned());
    }

    /// From now on, commands that change the play state get no answer.
    pub fn hang(&self) {
        self.hang.store(true, Ordering::SeqCst);
    }

    /// How often the client sent this command, for example `player/get_players`.
    pub fn count(&self, command: &str) -> usize {
        self.received()
            .iter()
            .filter(|l| l.split('?').next() == Some(command))
            .count()
    }

    /// Settings of the HEOS client for this port, with short times.
    pub fn config(&self) -> denon_marantz::heos::HeosConfig {
        let mut config = denon_marantz::heos::HeosConfig::default();
        config.port = self.port;
        config.connect_timeout = Duration::from_millis(500);
        config.write_timeout = Duration::from_millis(500);
        config.command_timeout = Duration::from_millis(500);
        config.slow_command_limit = Duration::from_millis(1000);
        // Above `WAIT_LIMIT`, so that a test sees a closed connection by the close and not by
        // the keep-alive.
        config.keep_alive = Duration::from_secs(30);
        config.reconnect_min = Duration::from_millis(50);
        config.reconnect_max = Duration::from_millis(200);
        config.now_playing_delay = Duration::from_millis(10);
        config
    }

    /// The command lines that the client sent, without `heos://`.
    pub fn received(&self) -> Vec<String> {
        self.received.lock().expect("lock").clone()
    }

    /// Change what plays and send the events of the change.
    pub fn play(&self, item: HeosItem) {
        let state = item.state;
        *self.item.lock().expect("lock") = item;
        for line in [
            format!(
                r#"{{"heos": {{"command": "event/player_state_changed", "message": "pid={HEOS_PID}&state={state}"}}}}"#
            ),
            format!(
                r#"{{"heos": {{"command": "event/player_now_playing_changed", "message": "pid={HEOS_PID}"}}}}"#
            ),
        ] {
            let _ = self.events.send(line);
        }
    }

    /// Send the event with the position and the length of what plays, in ms.
    pub fn progress(&self, position: u64, duration: u64) {
        let _ = self.events.send(format!(
            r#"{{"heos": {{"command": "event/player_now_playing_progress", "message": "pid={HEOS_PID}&cur_pos={position}&duration={duration}"}}}}"#
        ));
    }
}

/// What one connection of the fake HEOS port uses.
struct HeosLink {
    ip: Arc<Mutex<&'static str>>,
    item: Arc<Mutex<HeosItem>>,
    received: Arc<Mutex<Vec<String>>>,
    events: tokio::sync::broadcast::Sender<String>,
    hang: Arc<AtomicBool>,
    players: Hold,
    closes: Arc<Closes>,
    fails: Arc<Mutex<VecDeque<i32>>>,
}

async fn serve_heos(socket: TcpStream, fake: HeosLink) {
    use tokio::io::AsyncBufReadExt;
    let HeosLink {
        ip,
        item,
        received,
        events,
        hang,
        players,
        closes,
        fails,
    } = fake;
    let (reader, mut writer) = socket.into_split();
    let mut lines = tokio::io::BufReader::new(reader).lines();
    let mut registered: Option<tokio::sync::broadcast::Receiver<String>> = None;
    loop {
        let event = async {
            match registered.as_mut() {
                Some(events) => events.recv().await.ok(),
                None => std::future::pending().await,
            }
        };
        let out = tokio::select! {
            line = lines.next_line() => {
                let line = match line {
                    Ok(Some(line)) => line,
                    Ok(None) => {
                        let count = if still_reads(&mut writer).await {
                            &closes.graceful
                        } else {
                            &closes.other
                        };
                        count.fetch_add(1, Ordering::SeqCst);
                        return;
                    }
                    Err(_) => {
                        closes.other.fetch_add(1, Ordering::SeqCst);
                        return;
                    }
                };
                let line = line.trim_end().trim_start_matches("heos://").to_owned();
                let (name, args) = line.split_once('?').unwrap_or((&line, ""));
                let answer = heos_answer(name, args, *ip.lock().expect("lock"), &item.lock().expect("lock"));
                if name == "system/register_for_change_events" && args.contains("enable=on") {
                    registered = Some(events.subscribe());
                }
                received.lock().expect("lock").push(line.clone());
                if name == "player/set_play_state" && hang.load(Ordering::SeqCst) {
                    continue;
                }
                if name == "player/get_players" {
                    players.pass().await;
                }
                if name.starts_with("player/set_") || name.starts_with("player/play_") {
                    let eid = fails.lock().expect("lock").pop_front();
                    eid.map_or(answer, |eid| {
                        format!(
                            r#"{{"heos": {{"command": "{name}", "result": "fail", "message": "eid={eid}&text=Failed"}}}}"#
                        )
                    })
                } else {
                    answer
                }
            }
            Some(line) = event => line,
        };
        if writer
            .write_all(format!("{out}\r\n").as_bytes())
            .await
            .is_err()
        {
            closes.other.fetch_add(1, Ordering::SeqCst);
            return;
        }
    }
}

/// After the end of the stream from the client: true if the client still reads. A graceful close
/// reads until the device closes its side. A socket that the client dropped answers data with a
/// reset, and the next write fails.
async fn still_reads(writer: &mut OwnedWriteHalf) -> bool {
    if writer.write_all(b"\r\n").await.is_err() {
        return false;
    }
    // Time for a reset that must not come: on loopback, the reset of a dropped socket comes at
    // once. A graceful close reads for up to one second.
    tokio::time::sleep(Duration::from_millis(100)).await;
    writer.write_all(b"\r\n").await.is_ok()
}

fn heos_answer(name: &str, args: &str, ip: &str, item: &HeosItem) -> String {
    let head = |message: &str| {
        format!(r#""heos": {{"command": "{name}", "result": "success", "message": "{message}"}}"#)
    };
    match name {
        "player/get_players" => format!(
            r#"{{{}, "payload": [{{"name": "AVR", "pid": {HEOS_PID}, "model": "Denon AVR", "version": "{HEOS_VERSION}", "ip": "{ip}", "network": "wired"}}]}}"#,
            head("")
        ),
        "player/get_play_state" => format!(
            "{{{}}}",
            head(&format!("pid={HEOS_PID}&state={}", item.state))
        ),
        "player/get_play_mode" => format!(
            "{{{}}}",
            head(&format!("pid={HEOS_PID}&repeat=off&shuffle=off"))
        ),
        "player/get_now_playing_media" => format!(
            r#"{{{}, "payload": {{"type": "{}", "song": "{}", "station": "{}", "album": "{}", "artist": "{}", "image_url": "{}", "qid": 1, "sid": {}}}, "options": []}}"#,
            head(&format!("pid={HEOS_PID}")),
            item.kind,
            item.song,
            item.station,
            item.album,
            item.artist,
            item.image_url,
            item.sid
        ),
        _ => format!("{{{}}}", head(args)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`may_start_on`] is false for a port that a fake left and for a port that ends in 443.
    #[test]
    fn a_port_that_a_fake_left_is_not_a_free_port() {
        // The socket keeps the port: no other test has a fake on it.
        let (_socket, port) = closed_port();
        assert!(may_start_on(port));
        port_left(port);
        assert!(!may_start_on(port));
        assert!(!may_start_on(1443));
    }

    /// The port of [`refused_port`] and the port of a fake that left are in [`LEFT_PORTS`].
    #[tokio::test]
    async fn the_ports_that_must_stay_closed_are_listed() {
        let refused = refused_port().await;
        let receiver = Fake::start(true).await;
        receiver.leave();
        let telnet = FakeTelnet::start(|_| Vec::new()).await;
        telnet.leave();
        assert_eq!(
            [true; 3],
            [refused, receiver.port(), telnet.port].map(must_stay_closed),
            "the refused port, the receiver, telnet"
        );
    }

    /// A panic in a task of a fake fails the test when the fake is dropped.
    #[tokio::test]
    #[should_panic(expected = "1 task(s) of the fake panicked")]
    async fn a_panic_in_a_task_of_the_fake_fails_its_drop() {
        let telnet = FakeTelnet::start(|_| panic!("the answers fail")).await;
        let mut socket = TcpStream::connect(("127.0.0.1", telnet.port))
            .await
            .expect("connect to the fake");
        socket.write_all(b"PW?\r").await.expect("send the line");
        // The panic closes the connection without an answer.
        let mut answer = Vec::new();
        let _ = tokio::time::timeout(WAIT_LIMIT, socket.read_to_end(&mut answer))
            .await
            .expect("the fake closes the connection");
        assert!(answer.is_empty(), "{answer:?}");
    }

    /// The driver starts with the metadata of `driver.json`, answers a Remote and stops cleanly.
    #[tokio::test]
    async fn test_driver_answers_a_remote() {
        let driver = TestDriver::start().await;
        let mut remote = driver.remote().await;
        let response = remote
            .request("get_driver_metadata", None)
            .await
            .expect("an answer");
        assert_eq!(200, response["code"]);
        assert_eq!("denonavr_rs", response["msg_data"]["driver_id"]);
        assert_eq!(crate::APP_VERSION, response["msg_data"]["version"]);
        // The handle reaches the Remote. The state starts as `Connected`, so only a change is sent.
        driver
            .handle()
            .set_device_state(ucr_integration::DeviceState::Connecting)
            .await
            .expect("set the state");
        let event = remote.expect_event("device_state").await.expect("an event");
        assert_eq!("CONNECTING", event["msg_data"]["state"]);
        remote.close().await;
        driver.stop().await.expect("a clean stop");
    }
}
