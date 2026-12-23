// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

use super::host::{HostRequest, HostRequests, host};
use super::network::Detected;
use super::*;
use crate::config_store::{IdKind, ReceiverKind, VolumeStep, open_devices};
use crate::device::discovery::Identified;
use crate::test_support::{TestDriver, test_cfg, until};
use denon_marantz::{Info, QuerySet, ReceiverType};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use ucr_integration::i18n::Args;
use ucr_integration_testing::{SetupPage, SetupResult, SetupSession, SetupStep, TestRemote};

/// Receivers for the flow, without a network.
#[derive(Default)]
struct FakeNetwork {
    /// The result of each search.
    found: Mutex<Vec<Found>>,
    /// The receiver at an entered address.
    at_address: Mutex<Option<Found>>,
    /// The answer to each question for the defaults of a configured receiver.
    detected: Mutex<Option<Detected>>,
    /// The `ask_tuner` of each question for the defaults.
    asked_tuner: Mutex<Vec<bool>>,
    /// The IP addresses where another receiver answers.
    others: Mutex<Vec<String>>,
    /// The result of each resolve of a host name.
    resolved: Mutex<Option<Entered>>,
    /// The results of the next probes on the own connection. Empty: a complete probe.
    probes: Mutex<VecDeque<Result<ProbeResult, AvrError>>>,
    /// The number of probes on the own connection.
    own_probes: AtomicUsize,
    /// The texts of the address page that were asked.
    entered: Mutex<Vec<String>>,
    /// The host names that were resolved, with the ids of the receiver.
    resolves: Mutex<Vec<(String, StoredIds)>>,
    /// Each identify fails.
    identify_fails: AtomicBool,
    /// Each search fails with a timeout.
    search_fails: AtomicBool,
    /// While set, a probe on the own connection waits for the `Notify`, and sets the flag when
    /// it is dropped.
    held_probe: Mutex<Option<(Arc<tokio::sync::Notify>, Arc<AtomicBool>)>>,
}

/// Sets the flag when it is dropped.
struct SetOnDrop(Arc<AtomicBool>);

impl Drop for SetOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl FakeNetwork {
    /// The found receiver at `host`.
    fn at(&self, host: &str) -> Option<Found> {
        let found = self.found.lock().expect("lock");
        let entered = self.at_address.lock().expect("lock");
        found
            .iter()
            .chain(entered.iter())
            .find(|f| f.address == host)
            .cloned()
    }
}

impl Network for Arc<FakeNetwork> {
    fn search(&self) -> impl Future<Output = Result<Vec<Found>, AvrError>> + Send {
        let result = if self.search_fails.load(Ordering::Relaxed) {
            Err(AvrError::Timeout {
                request: "search".into(),
                limit: std::time::Duration::from_secs(1),
                sent: true,
            })
        } else {
            Ok(self.found.lock().expect("lock").clone())
        };
        std::future::ready(result)
    }

    fn at_address(&self, entered: String) -> impl Future<Output = Result<Found, AvrError>> + Send {
        self.entered.lock().expect("lock").push(entered);
        let found = self.at_address.lock().expect("lock").clone();
        std::future::ready(found.ok_or(AvrError::NotConnected))
    }

    fn identify(&self, host: &str) -> impl Future<Output = Result<Identified, SetupError>> + Send {
        let found = self
            .at(host)
            .filter(|_| !self.identify_fails.load(Ordering::Relaxed));
        std::future::ready(
            found
                .map(|found| identified(&found))
                .ok_or_else(|| SetupErrorKind::Timeout.into()),
        )
    }

    fn detect(&self, _: &str, ask_tuner: bool) -> impl Future<Output = Option<Detected>> + Send {
        self.asked_tuner.lock().expect("lock").push(ask_tuner);
        std::future::ready(*self.detected.lock().expect("lock"))
    }

    fn other_receiver_at(&self, ip: &str, _: &StoredIds) -> impl Future<Output = bool> + Send {
        let other = self.others.lock().expect("lock").iter().any(|o| o == ip);
        async move {
            // Fake delay: the answer comes after the time between two pages of the library, as
            // on a network, so a page in between would show.
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            other
        }
    }

    fn resolve(&self, host: String, ids: StoredIds) -> impl Future<Output = Entered> + Send {
        self.resolves
            .lock()
            .expect("lock")
            .push((host.clone(), ids));
        let resolved = self.resolved.lock().expect("lock").clone();
        std::future::ready(resolved.unwrap_or_else(|| Entered {
            address: host.clone(),
            host: Some(host),
        }))
    }

    fn probe(
        &self,
        _: &str,
        _: Info,
        _: QuerySet,
        _: &str,
    ) -> impl Future<Output = Result<ProbeResult, AvrError>> + Send {
        self.own_probes.fetch_add(1, Ordering::Relaxed);
        let next = self.probes.lock().expect("lock").pop_front();
        let held = self.held_probe.lock().expect("lock").clone();
        async move {
            if let Some((release, dropped)) = held {
                let _dropped = SetOnDrop(dropped);
                release.notified().await;
            }
            next.unwrap_or_else(|| Ok(complete_probe()))
        }
    }
}

/// A probe that the receiver answered in full.
fn complete_probe() -> ProbeResult {
    ProbeResult {
        complete: true,
        ..ProbeResult::default()
    }
}

/// What the receiver at `found` gives to the setup. A serial number as the id is trimmed, as
/// `Info::stable_id` does it.
fn identified(found: &Found) -> Identified {
    let (id, id_kind) = match (&found.mac, &found.serial) {
        (Some(mac), _) => (mac.clone(), IdKind::Mac),
        (None, Some(serial)) => (serial.trim().to_owned(), IdKind::Serial),
        (None, None) => panic!("a found receiver without ids"),
    };
    Identified {
        id,
        id_kind,
        serial: found.serial.clone(),
        mac: found.mac.clone(),
        name: found.name.clone(),
        model: found.model.clone(),
        is_denon: found.is_denon,
        is_dirac_supported: found.is_dirac_supported,
        support_sound_mode: true,
        kind: ReceiverKind::default(),
        info: Info::new(found.address.clone(), ReceiverType::AvrX2016, 8080),
    }
}

/// A receiver in the search.
fn found(name: &str, address: &str, mac: &str) -> Found {
    Found {
        address: address.into(),
        host: None,
        entered: false,
        name: name.into(),
        model: "AVR-X".into(),
        serial: None,
        mac: Some(mac.into()),
        is_denon: true,
        is_dirac_supported: false,
        has_tuner: Some(true),
        signal_check: true,
    }
}

/// The answers of the fake device manager to [`ManagerHost::probe`]. Empty: no telnet
/// connection.
#[derive(Default)]
struct FakeManager {
    answers: Mutex<VecDeque<HostProbe>>,
    /// The requests, in the order they came.
    events: Mutex<Vec<HostEvent>>,
}

/// A request to the [`FakeManager`], with the key of the receiver.
#[derive(Debug, Clone, PartialEq, Eq)]
enum HostEvent {
    Probe(String),
    StartAgain(String),
}

impl FakeManager {
    /// The requests, in the order they came.
    fn events(&self) -> Vec<HostEvent> {
        self.events.lock().expect("lock").clone()
    }

    /// The keys of the probes.
    fn probes(&self) -> Vec<String> {
        let events = self.events.lock().expect("lock");
        let probes = events.iter().filter_map(|e| match e {
            HostEvent::Probe(key) => Some(key.clone()),
            HostEvent::StartAgain(_) => None,
        });
        probes.collect()
    }

    /// The keys of the start requests.
    fn starts(&self) -> Vec<String> {
        let events = self.events.lock().expect("lock");
        let starts = events.iter().filter_map(|e| match e {
            HostEvent::StartAgain(key) => Some(key.clone()),
            HostEvent::Probe(_) => None,
        });
        starts.collect()
    }
}

/// Answers the requests of the setup like the device manager. A probe of the device actor is
/// stored, as the actor does. A start request is kept.
async fn run_manager(
    manager: Arc<FakeManager>,
    mut requests: HostRequests,
    store: DeviceStore<DeviceConfig>,
) {
    while let Some(request) = requests.next().await {
        let (key, reply) = match request {
            HostRequest::Probe(key, reply) => (key, reply),
            HostRequest::StartAgain(key) => {
                let start = HostEvent::StartAgain(key);
                manager.events.lock().expect("lock").push(start);
                continue;
            }
        };
        let probe = HostEvent::Probe(key.clone());
        manager.events.lock().expect("lock").push(probe);
        let answer = manager.answers.lock().expect("lock").pop_front();
        let answer = answer.unwrap_or(HostProbe::NoLink);
        if let HostProbe::Probed(Ok(probe)) = &answer {
            let probe = probe.clone();
            store
                .update(&key, |cfg| {
                    cfg.add_probe(probe);
                })
                .await
                .expect("stored");
        }
        let _ = reply.send(answer);
    }
}

/// A driver with the setup flow on a network, by default a [`FakeNetwork`], and a
/// [`FakeManager`].
struct Setup<N = Arc<FakeNetwork>> {
    driver: TestDriver,
    store: DeviceStore<DeviceConfig>,
    network: N,
    manager: Arc<FakeManager>,
    dir: PathBuf,
}

impl Setup {
    /// A driver with `devices` in the configuration directory of the test `name`. A search
    /// finds `found`.
    async fn start(name: &str, devices: &[DeviceConfig], found: Vec<Found>) -> Self {
        let network = Arc::<FakeNetwork>::default();
        *network.found.lock().expect("lock") = found;
        Self::start_on(name, devices, network).await
    }
}

impl<N: Network + Clone> Setup<N> {
    /// A driver with `devices` in the configuration directory of the test `name`, on `network`.
    async fn start_on(name: &str, devices: &[DeviceConfig], network: N) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "uc-intg-denonmarantz-setup-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let text = serde_json::to_vec(devices).expect("json");
        std::fs::write(dir.join("config.json"), text).expect("write");
        let store = open_devices(&dir).await.expect("store");
        let manager = Arc::<FakeManager>::default();
        let (host, requests) = host();
        tokio::spawn(run_manager(Arc::clone(&manager), requests, store.clone()));
        let flow = denon_flow(host, network.clone(), store.clone()).expect("texts");
        let driver = TestDriver::start_with(|b| b.setup(flow)).await;
        Self {
            driver,
            store,
            network,
            manager,
            dir,
        }
    }

    async fn remote(&self) -> TestRemote {
        self.driver.remote().await
    }

    fn stored(&self) -> Vec<DeviceConfig> {
        self.store.all()
    }
}

impl<N> Drop for Setup<N> {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

const ASKING: &str = "Asking the receiver…";
const ADVANCED: &str = "Advanced setup";
const ADDRESS: &str = "Address of the receiver";
const CHOICE: &str = "Choose your Denon or Marantz AVR";
const MENU: &str = "Configuration mode";
const TURN_ON: &str = "Turn on the receiver";
const RESTORE: &str = "Restore a backup";

/// Starts a setup, with "Advanced setup" ticked on the intro page if `expert`.
async fn start(remote: &mut TestRemote, reconfigure: bool, expert: bool) -> SetupSession<'_> {
    let intro = if expert {
        json!({ "uc.expert": "true" })
    } else {
        json!({})
    };
    remote
        .start_setup(reconfigure, intro)
        .await
        .expect("a setup")
}

/// The next step after the page while the setup asks the receiver, if it comes.
async fn after_asking(setup: &mut SetupSession<'_>) -> SetupStep {
    loop {
        match setup.next().await.expect("a step") {
            SetupStep::Page(page) if page.title() == ASKING => {
                assert!(page.is_confirmation());
            }
            step => return step,
        }
    }
}

/// The next page, after the page while the setup asks the receiver. It must have the title.
async fn page(setup: &mut SetupSession<'_>, title: &str) -> SetupPage {
    match after_asking(setup).await {
        SetupStep::Page(page) => {
            assert_eq!(title, page.title(), "{:?}", page.raw());
            page
        }
        SetupStep::Done(result) => panic!("{result:?} instead of the page {title}"),
    }
}

/// Answers the page and returns the next page, which must have the title.
async fn answer(setup: &mut SetupSession<'_>, values: Value, title: &str) -> SetupPage {
    setup.answer(values).await.expect("answered");
    page(setup, title).await
}

/// Answers the page and returns the result of the setup.
async fn last(setup: &mut SetupSession<'_>, values: Value) -> SetupResult {
    setup.answer(values).await.expect("answered");
    match after_asking(setup).await {
        SetupStep::Done(result) => result,
        SetupStep::Page(page) => panic!("the page {:?} instead of the result", page.raw()),
    }
}

/// The value of a field of a page.
fn field_value<'a>(page: &'a SetupPage, id: &str) -> &'a Value {
    let field = &page.field(id).expect("the field")["field"];
    let (_, kind) = field
        .as_object()
        .and_then(|f| f.iter().next())
        .expect("kind");
    &kind["value"]
}

/// The options page of a found receiver.
fn options_title(f: &Found) -> String {
    format!("Options for {}", f.label())
}

/// The option fields of a receiver with the signal check, before the note.
const OPTION_FIELDS: [&str; 7] = [
    "show_all_inputs",
    "manufacturer",
    "connection_mode",
    "is_dirac_supported",
    "has_tuner",
    "volume_step",
    "signal_poll_secs",
];

/// A configured receiver with a MAC address, at the address of [`living_room`].
fn configured() -> DeviceConfig {
    DeviceConfig {
        id: "0005CD000001".into(),
        id_kind: IdKind::Mac,
        name: "Living Room".into(),
        address: "192.0.2.10".into(),
        use_telnet: false,
        is_dirac_supported: Some(false),
        ..test_cfg()
    }
}

/// The receiver of [`configured`] in the search.
fn living_room() -> Found {
    found("Living Room", "192.0.2.10", "0005CD000001")
}

/// Each error of the receiver gives its kind and a text for the user.
#[test]
fn setup_errors_have_kind_and_text() {
    use error_texts as t;
    use std::io::ErrorKind;
    use ucr_integration::Text;
    use ucr_integration::setup::SetupErrorKind as K;
    let unexpected = Catalog::library().text("setup.error.unexpected");
    // A missing key gives the key as text.
    assert_ne!(Some("setup.error.unexpected"), unexpected.get("en"));
    let timed_out = |sent| AvrError::Timeout {
        request: "GET http://receiver/".into(),
        limit: std::time::Duration::from_secs(1),
        sent,
    };
    let network = |sent| AvrError::Network {
        request: "GET http://receiver/".into(),
        source: Box::new(std::io::Error::from(ErrorKind::ConnectionRefused)),
        sent,
    };
    let cases = [
        (timed_out(false), K::Timeout, Text::en(t::TIMEOUT)),
        (timed_out(true), K::Timeout, Text::en(t::TIMEOUT)),
        (
            network(false),
            K::ConnectionRefused,
            Text::en(t::UNREACHABLE),
        ),
        (
            network(true),
            K::ConnectionRefused,
            Text::en(t::UNREACHABLE),
        ),
        (AvrError::NotConnected, K::Other, unexpected.clone()),
        (AvrError::NothingRead, K::Other, unexpected),
    ];
    for (e, kind, text) in cases {
        let error = setup_error(&e);
        assert_eq!(kind, error.kind(), "{e}");
        assert_eq!(Some(&text), error.message(), "{e}");
        // A failed search keeps the kind and has its own text.
        let error = search_failed(&e);
        assert_eq!(kind, error.kind(), "{e}");
        assert_eq!(Some(&Text::en(t::SEARCH_FAILED)), error.message(), "{e}");
    }
}

/// A receiver that cannot be stored gives `Other` with a text for the user.
#[test]
fn store_errors_have_kind_and_text() {
    use ucr_integration::Text;
    use ucr_integration::setup::SetupErrorKind as K;
    let no_id = DeviceConfig {
        id: String::new(),
        ..configured()
    };
    let error = checked(no_id).expect_err("no id");
    assert_eq!(K::Other, error.kind());
    assert_eq!(Some(&Text::en(error_texts::NO_ID)), error.message());

    let bad_address = DeviceConfig {
        address: "a\nb".into(),
        ..configured()
    };
    let error = checked(bad_address).expect_err("an address that is not valid");
    assert_eq!(K::Other, error.kind());
    let text = Catalog::library().text("setup.devices.error.not_stored");
    assert_ne!(Some("setup.devices.error.not_stored"), text.get("en"));
    assert_eq!(Some(&text), error.message());
}

/// Each own text has a key of the library and replaces its text. A text with a placeholder of
/// the library keeps it.
#[test]
fn own_texts_replace_library_texts() {
    fn leaves(prefix: &str, value: &Value, out: &mut Vec<(String, String)>) {
        match value {
            Value::Object(map) => {
                for (k, v) in map {
                    let key = if prefix.is_empty() {
                        k.clone()
                    } else {
                        format!("{prefix}.{k}")
                    };
                    leaves(&key, v, out);
                }
            }
            Value::String(text) => out.push((prefix.to_owned(), text.clone())),
            other => panic!("{prefix}: {other}"),
        }
    }
    let mut own = Vec::new();
    leaves("", &serde_json::from_str(TEXTS).expect("json"), &mut own);
    assert!(own.len() > 10, "{own:?}");
    let library = Catalog::library();
    let texts = Catalog::builder()
        .language("en_US", TEXTS)
        .build()
        .expect("texts")
        .over(&library);
    let values = [("name", "@name@"), ("line", "7771"), ("column", "7772")];
    let args = Args::new()
        .with("name", "@name@")
        .with("line", 7771_usize)
        .with("column", 7772_usize);
    for (key, text) in &own {
        let base = library.format(key, &args);
        let base = base.get("en").expect("english");
        assert_ne!(key, base, "not a library key");
        let mut expected = text.clone();
        for (name, value) in values {
            let placeholder = format!("{{{name}}}");
            assert_eq!(
                base.contains(value),
                text.contains(&placeholder),
                "{key}: {name}"
            );
            expected = expected.replace(&placeholder, value);
        }
        assert_eq!(
            Some(expected.as_str()),
            texts.format(key, &args).get("en"),
            "{key}"
        );
    }
}

#[test]
fn addresses() {
    assert_eq!(Ok(None), parse_address(None));
    assert_eq!(Ok(None), parse_address(Some(" ")));
    assert_eq!(
        Ok(Some("192.0.2.2".to_owned())),
        parse_address(Some(" 192.0.2.2 "))
    );
    assert_eq!(
        Ok(Some("2001:db8::1".to_owned())),
        parse_address(Some("[2001:db8::1]"))
    );
    assert_eq!(
        Ok(Some("avr.local".to_owned())),
        parse_address(Some("avr.local"))
    );
    for text in ["avr.local:23", "http://avr", "192.0.2.0/24"] {
        let error = parse_address(Some(text)).expect_err(text);
        assert!(error.starts_with("Enter only an IP address"), "{error}");
    }
    let error = parse_address(Some("a b")).expect_err("space");
    assert_eq!("Invalid address: \"a b\"", error);
}

/// The address field of the configure page: the shown address keeps the address and the host
/// name, an empty field ends the host name, an IP address is checked, a name is resolved.
#[test]
fn the_address_field_of_the_configure_page() {
    let field = |text| match read_address(text, "avr.local") {
        Ok(AddressInput::Field(field)) => Ok(field),
        Ok(AddressInput::Host(host)) => Err(host),
        Err(e) => panic!("{e}"),
    };
    assert_eq!(Ok(AddressField::Missing), field(None));
    assert_eq!(Ok(AddressField::Missing), field(Some(" avr.local ")));
    assert_eq!(Ok(AddressField::Empty), field(Some("")));
    assert_eq!(
        Ok(AddressField::Entered {
            address: "192.0.2.3".into(),
            host: None
        }),
        field(Some("192.0.2.3"))
    );
    assert_eq!(Err("other.local".to_owned()), field(Some("other.local")));
    assert!(read_address(Some("x/y"), "avr.local").is_err());
}

/// The id of a found receiver: the configured receiver of it, else the MAC address, else the
/// serial number.
#[test]
fn candidate_ids() {
    let mut by_serial = found("A", "192.0.2.5", "0005CD000009");
    by_serial.mac = None;
    by_serial.serial = Some("SERIAL-5".into());
    assert_eq!("SERIAL-5", candidate_id(&by_serial, &[]));
    let new = found("B", "192.0.2.6", "0005CD000006");
    assert_eq!("0005CD000006", candidate_id(&new, &[]));
    // A configured receiver with the serial number as its id, found with both ids.
    let python = DeviceConfig {
        id: "SERIAL-7".into(),
        id_kind: IdKind::Serial,
        mac: Some("0005CD000007".into()),
        ..test_cfg()
    };
    let mut again = found("C", "192.0.2.7", "0005CD000007");
    again.serial = Some("SERIAL-7".into());
    assert_eq!("SERIAL-7", candidate_id(&again, &[configured(), python]));
    // Without ids: the address.
    let mut bare = found("D", "192.0.2.8", "0005CD000008");
    bare.mac = None;
    assert_eq!("192.0.2.8", candidate_id(&bare, &[]));
    // A serial number with a control character finds the receiver that is stored cleaned.
    let by_mac = DeviceConfig {
        id: "0005CD000007".into(),
        id_kind: IdKind::Mac,
        serial: Some("SERIAL-7".into()),
        ..test_cfg()
    };
    let mut control = found("C", "192.0.2.7", "0005CD000007");
    control.mac = None;
    control.serial = Some("SERIAL-\n7".into());
    assert_eq!("0005CD000007", candidate_id(&control, &[by_mac]));
    // A new receiver: the serial number as it is stored as the id, see `new_config`.
    control.serial = Some(" SERIAL-\n8 ".into());
    assert_eq!("SERIAL-8", candidate_id(&control, &[]));
    // A blank one: the address.
    control.serial = Some(" \n".into());
    assert_eq!("192.0.2.7", candidate_id(&control, &[]));
}

// The `#[proptest]` macro writes full paths that the lint finds not needed.
#[allow(unused_qualifications)]
mod props {
    use crate::config_store::{AddressField, DeviceConfig, merge};
    use crate::test_support::test_cfg;
    use proptest::prelude::*;
    use test_strategy::proptest;

    fn address() -> impl Strategy<Value = String> {
        prop::sample::select(&["192.0.2.1", "192.0.2.2", "avr.local"][..]).prop_map(str::to_owned)
    }

    fn host() -> impl Strategy<Value = Option<String>> {
        prop::option::of(
            prop::sample::select(&["avr.local", "den.local"][..]).prop_map(str::to_owned),
        )
    }

    fn field() -> impl Strategy<Value = AddressField> {
        prop_oneof![
            Just(AddressField::Missing),
            Just(AddressField::Empty),
            (address(), host()).prop_map(|(address, host)| AddressField::Entered { address, host }),
            address().prop_map(AddressField::Searched),
        ]
    }

    /// The address rule of the setup: each kind of field, and the merge with an address that
    /// the driver can have learned while the page was shown. A changed address of the page wins
    /// with its host name. Else the address of the driver stays, and a changed host name of the
    /// page wins.
    #[proptest]
    fn address_rule(
        #[strategy(address())] address: String,
        #[strategy(host())] host: Option<String>,
        #[strategy(prop::option::of(address()))] learned: Option<String>,
        #[strategy(field())] field: AddressField,
    ) {
        let before = DeviceConfig {
            address: address.clone(),
            host: host.clone(),
            ..test_cfg()
        };
        let mut edited = before.clone();
        edited.apply_address(field.clone());
        let expected = match field {
            AddressField::Missing => (address, host),
            AddressField::Empty => (address, None),
            AddressField::Entered { address, host } => (address, host),
            AddressField::Searched(found) if found == address => (address, host),
            AddressField::Searched(found) => (found, None),
        };
        prop_assert_eq!(&expected, &(edited.address.clone(), edited.host.clone()));
        // Nothing else changes.
        let rest = DeviceConfig {
            address: before.address.clone(),
            host: before.host.clone(),
            ..edited.clone()
        };
        prop_assert_eq!(&before, &rest);
        let mut stored = before.clone();
        if let Some(learned) = learned {
            stored.set_address(learned);
        }
        let merged = merge(Some(&before), &stored, edited);
        let (address, host) = (merged.address, merged.host);
        if expected.0 == before.address {
            prop_assert_eq!(&stored.address, &address);
            let page_host = expected.1 != before.host;
            let expected_host = if page_host { expected.1 } else { stored.host };
            prop_assert_eq!(expected_host, host);
        } else {
            prop_assert_eq!(expected, (address, host));
        }
    }
}

/// A first setup with one receiver in the search: the choice, the options and a probe on the
/// own connection. The receiver is stored with the options, and a text of the probe with a
/// line break is cleaned.
#[tokio::test]
async fn a_first_setup_adds_the_one_found_receiver() {
    let new = living_room();
    let setup = Setup::start("first-one", &[], vec![new.clone()]).await;
    let mut probe = complete_probe();
    probe.firmware.description = Some("1.0\n2".into());
    setup
        .network
        .probes
        .lock()
        .expect("lock")
        .push_back(Ok(probe));
    let mut remote = setup.remote().await;
    let mut session = start(&mut remote, false, false).await;
    let choice = page(&mut session, CHOICE).await;
    assert_eq!(vec!["0005CD000001"], choice.items("uc.choice"));
    let options = answer(
        &mut session,
        json!({ "uc.choice": "0005CD000001" }),
        &options_title(&new),
    )
    .await;
    let ids = options.field_ids();
    assert_eq!(OPTION_FIELDS.as_slice(), &ids[..7]);
    assert_eq!("info", ids[7]);
    assert_eq!("False", field_value(&options, "is_dirac_supported"));
    assert_eq!("True", field_value(&options, "has_tuner"));
    assert_eq!("use_telnet", field_value(&options, "connection_mode"));
    let values = json!({ "show_all_inputs": "true", "volume_step": "1" });
    assert_eq!(SetupResult::Completed, last(&mut session, values).await);

    let stored = setup.stored();
    assert_eq!(1, stored.len());
    let cfg = &stored[0];
    assert_eq!("0005CD000001", cfg.id);
    assert_eq!(IdKind::Mac, cfg.id_kind);
    assert_eq!(
        ("192.0.2.10", None),
        (cfg.address.as_str(), cfg.host.as_deref())
    );
    assert!(cfg.show_all_inputs && cfg.use_telnet && cfg.is_denon);
    assert_eq!(VolumeStep::One, cfg.volume_step);
    assert_eq!(
        (Some(false), Some(true)),
        (cfg.is_dirac_supported, cfg.tuner)
    );
    assert!(cfg.info().is_some());
    // The probe of the own connection, after the device manager had no connection.
    let probe = cfg.probe().expect("probe");
    assert_eq!(1, probe.number);
    assert_eq!(Some("1.02"), probe.firmware.description.as_deref());
    assert_eq!(1, setup.network.own_probes.load(Ordering::Relaxed));
    // The setup asks the manager to start the receiver if it has no actor, after the probe.
    let id = String::from("0005CD000001");
    assert_eq!(
        vec![HostEvent::Probe(id.clone()), HostEvent::StartAgain(id)],
        setup.manager.events()
    );
}

/// A build check: the flow of the driver builds with the receivers on the network and the
/// texts of the driver.
#[tokio::test]
async fn the_flow_of_the_driver_builds() {
    let dir = std::env::temp_dir().join(format!(
        "uc-intg-denonmarantz-setup-real-{}",
        std::process::id()
    ));
    let store = open_devices(&dir).await.expect("store");
    let (host, _requests) = host();
    let flow: DenonFlow = denon_flow(host, Receivers, store).expect("texts");
    let _ = std::fs::remove_dir_all(&dir);
    advanced_field_is_in_driver_json(&flow);
}

/// The setup page of `driver.json` has the field of the advanced setup of the flow.
fn advanced_field_is_in_driver_json(flow: &DenonFlow) {
    use ucr_integration::setup::field_ids::EXPERT;
    let form = ucr_integration::setup::Form::new("Setup").field(flow.advanced_field());
    let metadata = ucr_integration::DriverMetadata::new("test", "Test", "1.0.0")
        .expect("metadata")
        .with_setup_form(form);
    let expected =
        serde_json::to_value(&metadata).expect("json")["setup_data_schema"]["settings"][0].clone();
    assert_eq!(EXPERT, expected["id"]);
    assert_eq!(json!({ "checkbox": { "value": false } }), expected["field"]);
    let driver: Value =
        serde_json::from_str(include_str!("../../resources/driver.json")).expect("driver.json");
    let settings = driver["setup_data_schema"]["settings"]
        .as_array()
        .expect("settings");
    let field = settings
        .iter()
        .find(|s| s["id"] == EXPERT)
        .expect("the field of the advanced setup");
    assert_eq!(expected["field"], field["field"]);
    assert_eq!(expected["label"]["en"], field["label"]["en"]);
}

/// With several receivers, the options page has the defaults of the chosen one, and the first
/// setup replaces the other receivers. Over HTTP there is no probe. A configured receiver that
/// is found again at a new address keeps its id and the preset names, and the search address
/// ends its host name.
#[tokio::test]
async fn a_first_setup_with_several_receivers_uses_the_chosen_one() {
    let mut other = found("Kitchen", "192.0.2.11", "0005CD000002");
    other.is_dirac_supported = true;
    other.has_tuner = None;
    other.signal_check = false;
    let mut again = living_room();
    again.address = "192.0.2.12".into();
    let old = DeviceConfig {
        host: Some("avr.local".into()),
        tuner_preset_names: vec!["FM 1".into()],
        ..configured()
    };
    let gone = DeviceConfig {
        id: "SERIAL-9".into(),
        ..test_cfg()
    };
    let setup = Setup::start(
        "first-several",
        &[old, gone],
        vec![again.clone(), other.clone()],
    )
    .await;
    let mut remote = setup.remote().await;
    let mut session = start(&mut remote, false, false).await;
    let choice = page(&mut session, CHOICE).await;
    assert_eq!(
        vec!["0005CD000001", "0005CD000002"],
        choice.items("uc.choice")
    );
    let options = answer(
        &mut session,
        json!({ "uc.choice": "0005CD000002" }),
        &options_title(&other),
    )
    .await;
    // No signal field, and the tuner is not known.
    assert!(!options.field_ids().contains(&"signal_poll_secs"));
    assert_eq!("True", field_value(&options, "is_dirac_supported"));
    assert_eq!(
        "Receiver has an AM/FM tuner (the driver was unable to determine this capability)",
        options.field("has_tuner").expect("tuner")["label"]["en"]
    );
    let values = json!({ "connection_mode": "use_http" });
    assert_eq!(SetupResult::Completed, last(&mut session, values).await);
    let stored = setup.stored();
    assert_eq!(1, stored.len());
    assert_eq!("0005CD000002", stored[0].id);
    assert_eq!(Some(true), stored[0].is_dirac_supported);
    assert!(!stored[0].use_telnet && stored[0].probe().is_none());
    assert_eq!(Vec::<String>::new(), setup.manager.probes());

    // The configured receiver again, at a new address: it keeps its id and the names it
    // reported, and the search address ends its host name.
    let setup = Setup::start(
        "first-again",
        &[DeviceConfig {
            host: Some("avr.local".into()),
            tuner_preset_names: vec!["FM 1".into()],
            ..configured()
        }],
        vec![again.clone()],
    )
    .await;
    let mut remote = setup.remote().await;
    let mut session = start(&mut remote, false, false).await;
    page(&mut session, CHOICE).await;
    answer(
        &mut session,
        json!({ "uc.choice": "0005CD000001" }),
        &options_title(&again),
    )
    .await;
    let values = json!({ "connection_mode": "use_http" });
    assert_eq!(SetupResult::Completed, last(&mut session, values).await);
    let cfg = &setup.stored()[0];
    assert_eq!("0005CD000001", cfg.id);
    assert_eq!(vec!["FM 1".to_owned()], cfg.tuner_preset_names);
    assert_eq!(
        ("192.0.2.12", None),
        (cfg.address.as_str(), cfg.host.as_deref())
    );
}

/// The advanced setup offers the address of the receiver. The one receiver there needs no
/// choice. An entered host name is stored. A bad address shows the page again.
#[tokio::test]
async fn an_entered_address_adds_the_receiver_there() {
    let setup = Setup::start("address", &[], Vec::new()).await;
    let mut at = found("Den", "192.0.2.20", "0005CD000020");
    at.host = Some("den.local".into());
    at.entered = true;
    *setup.network.at_address.lock().expect("lock") = Some(at.clone());
    let mut remote = setup.remote().await;
    let mut session = start(&mut remote, false, true).await;
    let advanced = page(&mut session, ADVANCED).await;
    assert_eq!(
        vec!["search", "address", "restore"],
        advanced.items("uc.mode")
    );
    answer(&mut session, json!({ "uc.mode": "address" }), ADDRESS).await;
    let again = answer(
        &mut session,
        json!({ "uc.address": "den.local:23" }),
        ADDRESS,
    )
    .await;
    assert_eq!(Some("INVALID_INPUT"), again.error(), "{again:?}");
    assert!(
        again
            .error_message()
            .is_some_and(|m| m.starts_with("Enter only an IP address")),
        "{again:?}"
    );
    let again = answer(&mut session, json!({ "uc.address": "fe80::1" }), ADDRESS).await;
    assert_eq!(Some("INVALID_INPUT"), again.error(), "{again:?}");
    assert_eq!(
        Some(r#"A link-local IPv6 address needs a zone, for example fe80::1%eth0: "fe80::1""#),
        again.error_message(),
        "{again:?}"
    );
    answer(
        &mut session,
        json!({ "uc.address": "den.local" }),
        &options_title(&at),
    )
    .await;
    let values = json!({ "connection_mode": "use_http" });
    assert_eq!(SetupResult::Completed, last(&mut session, values).await);
    let cfg = &setup.stored()[0];
    assert_eq!(
        ("192.0.2.20", Some("den.local")),
        (cfg.address.as_str(), cfg.host.as_deref())
    );
    assert_eq!(
        ["den.local"],
        setup.network.entered.lock().expect("lock").as_slice()
    );

    // No receiver at the address: the address page again.
    *setup.network.at_address.lock().expect("lock") = None;
    let mut session = start(&mut remote, false, true).await;
    page(&mut session, ADVANCED).await;
    answer(&mut session, json!({ "uc.mode": "address" }), ADDRESS).await;
    let again = answer(&mut session, json!({ "uc.address": "192.0.2.21" }), ADDRESS).await;
    assert_eq!(Some("No receiver was found."), again.error_message());
    session.abort().await.expect("abort");
}

/// The probe of a new receiver with the main zone off asks to turn it on. The next probe
/// is stored; a skip stores the receiver without a probe.
#[tokio::test]
async fn a_probe_with_the_main_zone_off_asks_to_turn_it_on() {
    let new = living_room();
    let setup = Setup::start("turn-on", &[], vec![new.clone()]).await;
    setup.network.probes.lock().expect("lock").extend([
        Err(AvrError::MainZoneOff),
        Ok(complete_probe()),
        Err(AvrError::MainZoneOff),
    ]);
    let mut remote = setup.remote().await;
    let mut session = start(&mut remote, false, false).await;
    page(&mut session, CHOICE).await;
    let title = options_title(&new);
    answer(&mut session, json!({ "uc.choice": "0005CD000001" }), &title).await;
    let turn_on = answer(&mut session, json!({}), TURN_ON).await;
    assert_eq!(vec!["info", "skip"], turn_on.field_ids());
    let result = last(&mut session, json!({ "skip": "false" })).await;
    assert_eq!(SetupResult::Completed, result);
    let cfg = &setup.stored()[0];
    assert!(cfg.probe().is_some_and(|p| p.complete), "{cfg:?}");
    assert_eq!(2, setup.network.own_probes.load(Ordering::Relaxed));

    // Skipped: no new probe. The receiver keeps the probe that it has.
    let mut session = start(&mut remote, false, false).await;
    page(&mut session, CHOICE).await;
    answer(&mut session, json!({ "uc.choice": "0005CD000001" }), &title).await;
    answer(&mut session, json!({}), TURN_ON).await;
    let result = last(&mut session, json!({ "skip": "true" })).await;
    assert_eq!(SetupResult::Completed, result);
    assert_eq!(Some(1), setup.stored()[0].probe().map(|p| p.number));
    assert_eq!(3, setup.network.own_probes.load(Ordering::Relaxed));
}

/// The configure action asks the receiver for Dirac, and for the tuner only if it was never
/// set. Without the advanced setup the page has no address. The menu has the actions of the
/// library and the configure action.
#[tokio::test]
async fn configure_asks_the_receiver_for_dirac_and_the_tuner() {
    let setup = Setup::start("configure", &[configured()], Vec::new()).await;
    *setup.network.detected.lock().expect("lock") = Some(Detected {
        dirac: true,
        tuner: Some(false),
        signal_check: true,
    });
    let mut remote = setup.remote().await;
    let mut session = start(&mut remote, true, false).await;
    let menu = page(&mut session, MENU).await;
    assert_eq!(
        vec!["add", "remove", "reset", "configure_device"],
        menu.items("uc.action")
    );
    let options = answer(
        &mut session,
        json!({ "uc.action": "configure_device" }),
        "Configure Living Room",
    )
    .await;
    assert!(!options.field_ids().contains(&"address"));
    assert!(options.field_ids().contains(&"probe_again"));
    assert_eq!("True", field_value(&options, "is_dirac_supported"));
    assert_eq!("False", field_value(&options, "has_tuner"));
    assert_eq!(SetupResult::Completed, last(&mut session, json!({})).await);
    let cfg = &setup.stored()[0];
    assert_eq!(
        (Some(true), Some(false)),
        (cfg.is_dirac_supported, cfg.tuner)
    );
    assert_eq!("192.0.2.10", cfg.address);

    // The tuner is set now: it is not asked again. A receiver without an answer shows the
    // stored values.
    *setup.network.detected.lock().expect("lock") = None;
    let mut session = start(&mut remote, true, false).await;
    page(&mut session, MENU).await;
    let options = answer(
        &mut session,
        json!({ "uc.action": "configure_device" }),
        "Configure Living Room",
    )
    .await;
    assert_eq!("False", field_value(&options, "has_tuner"));
    let values = json!({ "is_dirac_supported": "False" });
    assert_eq!(SetupResult::Completed, last(&mut session, values).await);
    assert_eq!(Some(false), setup.stored()[0].is_dirac_supported);
    assert_eq!(
        [true, false],
        setup.network.asked_tuner.lock().expect("lock").as_slice()
    );
    // Each save asks for a start of a receiver without an actor, also one with the same values.
    let id = configured().id;
    assert_eq!(vec![id.clone(), id], setup.manager.starts());
}

/// In the advanced setup the configure page has the address. Another receiver at a new IP
/// address shows the page again; a host name is resolved. A probe through the device actor
/// is kept.
#[tokio::test]
async fn configure_in_the_advanced_setup_changes_the_address() {
    let setup = Setup::start("configure-address", &[configured()], Vec::new()).await;
    setup
        .network
        .others
        .lock()
        .expect("lock")
        .push("192.0.2.30".into());
    let mut remote = setup.remote().await;
    let mut session = start(&mut remote, true, true).await;
    page(&mut session, MENU).await;
    let title = "Configure Living Room";
    let options = answer(
        &mut session,
        json!({ "uc.action": "configure_device" }),
        title,
    )
    .await;
    assert_eq!("address", options.field_ids()[0]);
    assert_eq!("192.0.2.10", field_value(&options, "address"));
    let again = answer(&mut session, json!({ "address": "192.0.2.30" }), title).await;
    assert_eq!(
        Some("Another receiver answers at 192.0.2.30"),
        again.error_message()
    );
    let values = json!({ "address": "192.0.2.31" });
    assert_eq!(SetupResult::Completed, last(&mut session, values).await);
    let cfg = &setup.stored()[0];
    assert_eq!(
        ("192.0.2.31", None),
        (cfg.address.as_str(), cfg.host.as_deref())
    );

    // A host name, with a probe through the device actor.
    *setup.network.resolved.lock().expect("lock") = Some(Entered {
        address: "192.0.2.40".into(),
        host: Some("avr.local".into()),
    });
    let probe = ProbeResult {
        complete: true,
        ..ProbeResult::default()
    };
    setup
        .manager
        .answers
        .lock()
        .expect("lock")
        .push_back(HostProbe::Probed(Ok(probe)));
    let mut session = start(&mut remote, true, true).await;
    page(&mut session, MENU).await;
    answer(
        &mut session,
        json!({ "uc.action": "configure_device" }),
        title,
    )
    .await;
    let values = json!({
        "address": "avr.local",
        "connection_mode": "use_telnet",
        "probe_again": "true"
    });
    assert_eq!(SetupResult::Completed, last(&mut session, values).await);
    let cfg = &setup.stored()[0];
    assert_eq!(
        ("192.0.2.40", Some("avr.local")),
        (cfg.address.as_str(), cfg.host.as_deref())
    );
    assert!(cfg.use_telnet);
    assert!(
        cfg.probe().is_some_and(|p| p.complete && p.number == 1),
        "{cfg:?}"
    );
    assert_eq!(0, setup.network.own_probes.load(Ordering::Relaxed));
    assert_eq!(
        [("avr.local".to_owned(), StoredIds::of(&configured()))],
        setup.network.resolves.lock().expect("lock").as_slice()
    );

    // An empty field ends the host name.
    let mut session = start(&mut remote, true, true).await;
    page(&mut session, MENU).await;
    let options = answer(
        &mut session,
        json!({ "uc.action": "configure_device" }),
        title,
    )
    .await;
    assert_eq!("avr.local", field_value(&options, "address"));
    assert_eq!(
        SetupResult::Completed,
        last(&mut session, json!({ "address": "" })).await
    );
    let cfg = &setup.stored()[0];
    assert_eq!(
        ("192.0.2.40", None),
        (cfg.address.as_str(), cfg.host.as_deref())
    );
}

/// An address that the driver learns while the configure page is shown stays when the page
/// keeps the address or empties the field, and the page wins when it changes the address.
#[tokio::test]
async fn configure_keeps_an_address_learned_during_the_page() {
    let setup = Setup::start("configure-learned", &[configured()], Vec::new()).await;
    let learn = async |address: &str| {
        let address = address.to_owned();
        let id = configured().id;
        let changed = setup.store.update(&id, |cfg| cfg.address = address);
        assert!(changed.await.expect("stored"));
    };
    let mut remote = setup.remote().await;
    let title = "Configure Living Room";
    // Without the advanced setup the page has no address.
    let mut session = start(&mut remote, true, false).await;
    page(&mut session, MENU).await;
    answer(
        &mut session,
        json!({ "uc.action": "configure_device" }),
        title,
    )
    .await;
    learn("192.0.2.98").await;
    let values = json!({ "volume_step": "1" });
    assert_eq!(SetupResult::Completed, last(&mut session, values).await);
    let cfg = &setup.stored()[0];
    assert_eq!("192.0.2.98", cfg.address);
    assert_eq!(VolumeStep::One, cfg.volume_step);

    // The advanced setup, with the shown address unchanged.
    let mut session = start(&mut remote, true, true).await;
    page(&mut session, MENU).await;
    answer(
        &mut session,
        json!({ "uc.action": "configure_device" }),
        title,
    )
    .await;
    learn("192.0.2.99").await;
    let values = json!({ "address": "192.0.2.98" });
    assert_eq!(SetupResult::Completed, last(&mut session, values).await);
    assert_eq!("192.0.2.99", setup.stored()[0].address);

    // A changed address wins.
    let mut session = start(&mut remote, true, true).await;
    page(&mut session, MENU).await;
    answer(
        &mut session,
        json!({ "uc.action": "configure_device" }),
        title,
    )
    .await;
    learn("192.0.2.97").await;
    let values = json!({ "address": "192.0.2.31" });
    assert_eq!(SetupResult::Completed, last(&mut session, values).await);
    assert_eq!("192.0.2.31", setup.stored()[0].address);

    // An empty field keeps the learned address and ends the host name.
    let id = configured().id;
    let named = setup
        .store
        .update(&id, |cfg| cfg.host = Some("avr.local".into()));
    assert!(named.await.expect("stored"));
    let mut session = start(&mut remote, true, true).await;
    page(&mut session, MENU).await;
    answer(
        &mut session,
        json!({ "uc.action": "configure_device" }),
        title,
    )
    .await;
    learn("192.0.2.96").await;
    let values = json!({ "address": "" });
    assert_eq!(SetupResult::Completed, last(&mut session, values).await);
    let cfg = &setup.stored()[0];
    assert_eq!(
        ("192.0.2.96", None),
        (cfg.address.as_str(), cfg.host.as_deref())
    );
}

/// A backup in the old format, an object with a version, is refused with a text that says that
/// it must be made again. Nothing changes.
#[tokio::test]
async fn a_restore_of_an_old_backup_is_refused() {
    let setup = Setup::start("restore", &[configured()], Vec::new()).await;
    let mut remote = setup.remote().await;
    let mut session = start(&mut remote, false, true).await;
    page(&mut session, ADVANCED).await;
    let restore = answer(&mut session, json!({ "uc.mode": "restore" }), RESTORE).await;
    assert!(restore.field_ids().contains(&"uc.config"));
    let old = json!({ "version": 1, "devices": [configured()] }).to_string();
    let again = answer(&mut session, json!({ "uc.config": old }), RESTORE).await;
    let message = again.error_message().expect("a message");
    assert!(message.contains("make a new backup"), "{message}");
    session.abort().await.expect("abort");
    assert_eq!(vec![configured()], setup.stored());
}

/// A restore with one bad receiver is refused, and nothing changes. A name with a control character
/// is restored without it.
#[tokio::test]
async fn a_restore_refuses_a_bad_receiver_and_cleans_a_name() {
    let setup = Setup::start("restore-check", &[configured()], Vec::new()).await;
    let mut remote = setup.remote().await;
    let mut session = start(&mut remote, false, true).await;
    page(&mut session, ADVANCED).await;
    answer(&mut session, json!({ "uc.mode": "restore" }), RESTORE).await;
    let second = DeviceConfig {
        id: String::new(),
        ..configured()
    };
    let bad = serde_json::to_string(&[configured(), second]).expect("json");
    let again = answer(&mut session, json!({ "uc.config": bad }), RESTORE).await;
    assert!(again.error_message().is_some(), "{:?}", again.raw());
    assert_eq!(vec![configured()], setup.stored());
    // A long id is a rule of the driver, not of the library.
    let long_id = DeviceConfig {
        id: "x".repeat(101),
        ..configured()
    };
    let bad = serde_json::to_string(&[configured(), long_id]).expect("json");
    let again = answer(&mut session, json!({ "uc.config": bad }), RESTORE).await;
    assert!(again.error_message().is_some(), "{:?}", again.raw());
    assert_eq!(vec![configured()], setup.stored());

    let named = DeviceConfig {
        name: "A\nB".into(),
        ..configured()
    };
    let backup = serde_json::to_string(&[named]).expect("json");
    let result = last(&mut session, json!({ "uc.config": backup })).await;
    assert_eq!(SetupResult::Completed, result);
    let expected = DeviceConfig {
        name: "AB".into(),
        ..configured()
    };
    assert_eq!(vec![expected], setup.stored());
    // Only the restore that passes the checks asks for a start.
    assert_eq!(vec![configured().id], setup.manager.starts());
}

/// A link-local IPv6 address is accepted only with a zone, with or without brackets. Without a
/// zone, the message says that the address needs one, with an example and the entered text.
#[test]
fn a_link_local_address_needs_a_zone() {
    for (accepted, stored) in [
        ("fe80::1%eth0", "fe80::1%eth0"),
        ("[fe80::1%eth0]", "fe80::1%eth0"),
        ("febf::1%en0", "febf::1%en0"),
        // Not link-local.
        ("fec0::1", "fec0::1"),
        ("[fe7f::1]", "fe7f::1"),
        ("::ffff:169.254.1.1", "::ffff:169.254.1.1"),
        ("169.254.1.1", "169.254.1.1"),
        // A host name.
        ("fe80.local", "fe80.local"),
    ] {
        assert_eq!(
            Ok(Some(stored.to_owned())),
            parse_address(Some(accepted)),
            "{accepted}"
        );
    }
    for refused in ["fe80::1", "[fe80::1]", "FE80::1", "febf::1", "[fe80::]"] {
        assert_eq!(
            Err(format!(
                "A link-local IPv6 address needs a zone, for example fe80::1%eth0: {refused:?}"
            )),
            parse_address(Some(refused))
        );
    }
    // An empty zone is not a zone.
    let message = parse_address(Some("fe80::1%")).expect_err("an empty zone");
    assert!(message.starts_with("Enter only an IP address"), "{message}");
}

/// A refused address is echoed on one line and cut to its start. An IPv6 address keeps its zone,
/// and a port after it is refused.
#[test]
fn refused_addresses_are_echoed_on_one_line() {
    use crate::config_store::MAX_ADDRESS_LEN;
    assert_eq!(
        Ok(Some("fe80::1%eth0".to_owned())),
        parse_address(Some("[fe80::1%eth0]"))
    );
    assert_eq!(
        Ok(Some("2001:db8::1".to_owned())),
        parse_address(Some("2001:db8::1"))
    );
    for refused in [
        "[]",
        "[avr.local]",
        "[192.0.2.1]",
        "[avr",
        "avr]",
        "192.0.2.6:8080",
        "avr.local:23",
        "http://192.0.2.6",
        "avr.local/",
        "[fe80::1]:80",
        "[avr.local:80]",
        "fe80::1%eth0/24",
    ] {
        let message = parse_address(Some(refused)).expect_err(refused);
        assert!(message.starts_with("Enter only an IP address"), "{message}");
        assert!(message.ends_with(&format!("{refused:?}")), "{message}");
    }
    let name = "a".repeat(MAX_ADDRESS_LEN);
    assert_eq!(Ok(Some(name.clone())), parse_address(Some(&name)));
    let long = "a".repeat(MAX_ADDRESS_LEN + 1);
    // The message shows only the start of the text.
    assert_eq!(
        Err(format!(
            "Invalid address: {:?}",
            "a".repeat(ADDRESS_ECHO_LEN)
        )),
        parse_address(Some(&long))
    );
    // A line break or another control character is escaped: the message is on one line.
    assert_eq!(
        Err(r#"Invalid address: "avr\nlocal\r\n2""#.to_owned()),
        parse_address(Some("avr\nlocal\r\n2"))
    );
    assert_eq!(
        Err(r#"Invalid address: "avr\u{7}:23""#.to_owned()),
        parse_address(Some("avr\u{7}:23"))
    );
    // These are not white space.
    for refused in [
        "avr\u{0}local",
        "avr\u{7}",
        "\u{1b}[0mavr",
        "192.0.2.6\u{7f}",
        "avr\u{9b}local",
        "[fe80::1%eth0\u{1}]",
    ] {
        assert_eq!(
            Err(format!("Invalid address: {refused:?}")),
            parse_address(Some(refused))
        );
    }
    // Other characters that are not ASCII are not control characters.
    assert_eq!(
        Ok(Some("avr-\u{e5}.local".to_owned())),
        parse_address(Some("avr-\u{e5}.local"))
    );
}

/// The answers of a page.
fn input(values: &[(&str, &str)]) -> InputValues {
    values.iter().copied().collect()
}

/// Options with the signal field.
fn shown_options() -> Options {
    Options {
        show_all_inputs: false,
        is_denon: true,
        use_telnet: true,
        is_dirac_supported: false,
        has_tuner: true,
        tuner_unknown: false,
        signal_poll_secs: 0,
        volume_step: VolumeStep::Half,
        signal_check: true,
    }
}

/// The option fields of a page are read. A missing field keeps the shown value. Only the value
/// `1` of the volume step is 1 dB.
#[test]
fn options_are_read() {
    let read = shown_options()
        .read(&input(&[
            ("manufacturer", "marantz"),
            ("show_all_inputs", "true"),
            ("connection_mode", "use_http"),
            ("is_dirac_supported", "True"),
            ("has_tuner", "False"),
            ("signal_poll_secs", "10"),
            ("volume_step", "1"),
        ]))
        .expect("ok");
    assert!(!read.is_denon && read.show_all_inputs && !read.use_telnet);
    assert!(read.is_dirac_supported && !read.has_tuner);
    assert_eq!(10, read.signal_poll_secs);
    assert_eq!(VolumeStep::One, read.volume_step);
    for value in ["0.5", "2", ""] {
        let step = read.read(&input(&[("volume_step", value)])).expect("ok");
        assert_eq!(VolumeStep::Half, step.volume_step, "{value}");
    }
    assert_eq!(Ok(shown_options()), shown_options().read(&input(&[])));
    assert_eq!(Ok(read), read.read(&input(&[])));
    // The manufacturer: "denon" at the start, in any case.
    for (value, is_denon) in [
        ("DENON", true),
        ("Denon AVR", true),
        ("Den", false),
        ("€€", false),
    ] {
        let m = read.read(&input(&[("manufacturer", value)])).expect("ok");
        assert_eq!(is_denon, m.is_denon, "{value}");
    }
}

/// The signal time is 0, or from the lowest time to the highest. An empty field is the
/// default.
#[test]
fn the_signal_time_is_0_or_at_least_the_lowest_time() {
    use crate::config_store::{DEFAULT_SIGNAL_SECS, MIN_SIGNAL_SECS};
    use pages::MAX_SIGNAL_POLL_SECS;
    let read = |value| {
        shown_options()
            .read(&input(&[("signal_poll_secs", value)]))
            .map(|o| o.signal_poll_secs)
    };
    assert_eq!(Ok(0), read("0"));
    assert_eq!(Ok(MIN_SIGNAL_SECS), read(" 3 "));
    assert_eq!(Ok(DEFAULT_SIGNAL_SECS), read(""));
    assert_eq!(Ok(MAX_SIGNAL_POLL_SECS), read("3600"));
    let message = format!(
        "The signal check time must be 0 or from {MIN_SIGNAL_SECS} to {MAX_SIGNAL_POLL_SECS}"
    );
    for value in ["1", "2", "3601", "-1", "99999", "x"] {
        assert_eq!(Err(message.clone()), read(value), "{value}");
    }
}

/// The signal field of a configured receiver follows its stored version, and its time is cut
/// to the field limit. A found receiver gets the default time and the check of the search.
#[test]
fn the_signal_field_comes_from_the_configuration_and_the_search() {
    use crate::config_store::{DEFAULT_SIGNAL_SECS, MIN_SIGNAL_SECS};
    let of = |json: &str| Options::of(&serde_json::from_str::<DeviceConfig>(json).expect("json"));
    let old = of(r#"{"id":"A","name":"N","address":"h","comm_api_version":"0300"}"#);
    assert!(!old.signal_check);
    let low = of(r#"{"id":"A","name":"N","address":"h","signal_poll_secs":1}"#);
    assert!(low.signal_check);
    assert_eq!(MIN_SIGNAL_SECS, low.signal_poll_secs);
    let high = of(r#"{"id":"A","name":"N","address":"h","signal_poll_secs":60000}"#);
    assert_eq!(pages::MAX_SIGNAL_POLL_SECS, high.signal_poll_secs);
    let mut search = living_room();
    search.signal_check = false;
    search.has_tuner = None;
    let options = Options::for_found(&search);
    assert_eq!(DEFAULT_SIGNAL_SECS, options.signal_poll_secs);
    assert!(!options.signal_check && options.tuner_unknown && options.has_tuner);
}

/// The search uses the signal check rule of the configuration: a receiver without a version is
/// old, and a version that cannot be read is not known.
#[test]
fn the_search_uses_the_signal_check_rule_of_the_configuration() {
    let check = |version: Option<&str>| {
        let cfg: DeviceConfig =
            serde_json::from_str(r#"{"id":"A","name":"N","address":"h"}"#).expect("json");
        let mut info = crate::config_store::read_with_version(cfg, "0301")
            .info()
            .cloned()
            .expect("info");
        info.comm_api_version = version.map(str::to_owned);
        network::signal_check(&info)
    };
    assert!(check(Some("0301")));
    assert!(!check(Some("0300")));
    assert!(!check(None));
    assert!(check(Some("abc")));
}

/// A configured receiver of the same receiver gives the fields that the setup does not read
/// from the receiver, the fields that this version does not know, and a newer probe.
#[test]
fn keep_stored_takes_what_the_setup_does_not_read() {
    let mut old = crate::config_store::with_unknown(DeviceConfig {
        id: "SERIAL-1".into(),
        id_kind: IdKind::Serial,
        tuner_presets_lettered: Some(true),
        tuner_preset_names: vec!["FM 1".into()],
        network_favorite_names: vec!["Radio".into()],
        ..test_cfg()
    });
    old.add_probe(complete_probe());
    assert!(old.raise_reported_subwoofers(2));
    let answered = QuerySet::EMPTY.with(denon_marantz::Query::LfeLevel);
    assert!(old.add_answered_queries(answered));
    let mut cfg = DeviceConfig {
        id: "0005CD000001".into(),
        id_kind: IdKind::Mac,
        address: "192.0.2.77".into(),
        ..test_cfg()
    };
    keep_stored(&mut cfg, &old);
    assert_eq!(Some(2), cfg.reported_subwoofers);
    assert_eq!(answered, cfg.answered_queries);
    assert_eq!(("SERIAL-1", IdKind::Serial), (cfg.id.as_str(), cfg.id_kind));
    assert_eq!(Some(true), cfg.tuner_presets_lettered);
    assert_eq!(old.tuner_preset_names, cfg.tuner_preset_names);
    assert_eq!(old.network_favorite_names, cfg.network_favorite_names);
    assert_eq!(old.unknown, cfg.unknown);
    assert_eq!(Some(1), cfg.probe().map(|p| p.number));
    // The address of the setup stays.
    assert_eq!("192.0.2.77", cfg.address);
}

/// The notes before a probe start with the telnet note, say that the main zone must be on and
/// say how long the probe takes.
#[test]
fn the_notes_before_a_probe_say_what_it_needs() {
    for note in [pages::PROBE_NOTE, pages::PROBE_AGAIN_NOTE] {
        assert!(note.starts_with(pages::telnet_note!()), "{note}");
        assert!(note.contains(pages::main_zone_note!()), "{note}");
        assert!(note.contains(pages::probe_time!()), "{note}");
    }
}

/// No field of the own pages has an id with the prefix of the library fields, so an own id never
/// clashes with one. The ids are read from the debug text of each form, which has no other
/// getter.
#[test]
fn own_field_ids_have_no_library_prefix() {
    use ucr_integration::setup::field_ids::PREFIX;
    let found = living_room();
    let cfg = test_cfg();
    let forms = [
        pages::options(&found, Options::for_found(&found)),
        pages::configure(&cfg, Options::of(&cfg), true),
        pages::turn_on("Living Room"),
    ];
    let library = format!("id: \"{PREFIX}");
    for form in forms {
        let text = format!("{form:?}");
        // The debug text shows the field ids as `id: "<id>"`.
        assert!(text.contains("id: \""), "{text}");
        assert!(!text.contains(&library), "{text}");
    }
}

/// The options page has the labels of the Python integration and the probe note last. Invalid
/// options show the page again with the error, and the next answer is read.
#[tokio::test]
async fn invalid_options_of_a_new_receiver_show_the_options_page_again() {
    use crate::config_store::MIN_SIGNAL_SECS;
    let new = living_room();
    let setup = Setup::start("pair-invalid", &[], vec![new.clone()]).await;
    let mut remote = setup.remote().await;
    let mut session = start(&mut remote, false, false).await;
    page(&mut session, CHOICE).await;
    let title = options_title(&new);
    let options = answer(&mut session, json!({ "uc.choice": "0005CD000001" }), &title).await;
    let label = |id: &str| options.field(id).expect("the field")["label"]["en"].clone();
    assert_eq!("Show all sources", label("show_all_inputs"));
    assert_eq!("Select manufacturer", label("manufacturer"));
    assert_eq!("Connection mode", label("connection_mode"));
    assert_eq!("Device supports Dirac", label("is_dirac_supported"));
    assert_eq!("Receiver has an AM/FM tuner", label("has_tuner"));
    assert_eq!(
        "Volume step of the volume up and down commands",
        label("volume_step")
    );
    assert_eq!(vec!["0.5", "1"], options.items("volume_step"));
    assert_eq!("0.5", field_value(&options, "volume_step"));
    assert_eq!(pages::PROBE_NOTE, field_value(&options, "info")["en"]);
    let values = json!({ "signal_poll_secs": "1", "connection_mode": "use_http" });
    let again = answer(&mut session, values, &title).await;
    let message = format!(
        "The signal check time must be 0 or from {MIN_SIGNAL_SECS} to {}",
        pages::MAX_SIGNAL_POLL_SECS
    );
    assert_eq!(Some(message.as_str()), again.error_message());
    assert_eq!(Vec::<DeviceConfig>::new(), setup.stored());
    let values = json!({ "signal_poll_secs": "30", "connection_mode": "use_http" });
    assert_eq!(SetupResult::Completed, last(&mut session, values).await);
    assert_eq!(Some(30), setup.stored()[0].signal_poll_secs);
}

/// A probe that fails with an error other than the main zone off adds the receiver without a
/// probe.
#[tokio::test]
async fn a_failed_probe_adds_the_receiver_without_it() {
    let new = living_room();
    let setup = Setup::start("probe-failed", &[], vec![new.clone()]).await;
    setup
        .network
        .probes
        .lock()
        .expect("lock")
        .push_back(Err(AvrError::NotConnected));
    let mut remote = setup.remote().await;
    let mut session = start(&mut remote, false, false).await;
    page(&mut session, CHOICE).await;
    let title = options_title(&new);
    answer(&mut session, json!({ "uc.choice": "0005CD000001" }), &title).await;
    assert_eq!(SetupResult::Completed, last(&mut session, json!({})).await);
    let cfg = &setup.stored()[0];
    assert!(cfg.use_telnet && cfg.probe().is_none(), "{cfg:?}");
    assert_eq!(1, setup.network.own_probes.load(Ordering::Relaxed));
}

/// The probe of the configure page asks to turn the receiver on when the main zone is off. The
/// probe of the device actor after that is kept.
#[tokio::test]
async fn configure_asks_to_turn_the_receiver_on_for_the_probe() {
    let setup = Setup::start("configure-turn-on", &[configured()], Vec::new()).await;
    setup.manager.answers.lock().expect("lock").extend([
        HostProbe::Probed(Err(AvrError::MainZoneOff)),
        HostProbe::Probed(Ok(complete_probe())),
    ]);
    let mut remote = setup.remote().await;
    let mut session = start(&mut remote, true, false).await;
    page(&mut session, MENU).await;
    let title = "Configure Living Room";
    let options = answer(
        &mut session,
        json!({ "uc.action": "configure_device" }),
        title,
    )
    .await;
    assert_eq!(pages::PROBE_AGAIN_NOTE, field_value(&options, "info")["en"]);
    let values = json!({ "connection_mode": "use_telnet", "probe_again": "true" });
    let turn_on = answer(&mut session, values, TURN_ON).await;
    let text = &field_value(&turn_on, "info")["en"];
    assert!(
        text.as_str()
            .is_some_and(|t| t.contains(pages::probe_time!())),
        "{text}"
    );
    let result = last(&mut session, json!({ "skip": "false" })).await;
    assert_eq!(SetupResult::Completed, result);
    let cfg = &setup.stored()[0];
    assert!(cfg.use_telnet, "{cfg:?}");
    assert!(cfg.probe().is_some_and(|p| p.complete), "{cfg:?}");
    // The start request comes after the probes.
    let id = configured().id;
    let probe = HostEvent::Probe(id.clone());
    assert_eq!(
        vec![probe.clone(), probe, HostEvent::StartAgain(id)],
        setup.manager.events()
    );
    assert_eq!(0, setup.network.own_probes.load(Ordering::Relaxed));
}

/// A configure probes only with telnet and the box ticked: with telnet and no tick, and with
/// HTTP and the tick, neither the device actor nor the own connection is asked.
#[tokio::test]
async fn configure_probes_only_with_telnet_and_the_box_ticked() {
    let setup = Setup::start("configure-no-probe", &[configured()], Vec::new()).await;
    let mut remote = setup.remote().await;
    let title = "Configure Living Room";
    for values in [
        json!({ "connection_mode": "use_telnet", "probe_again": "false" }),
        json!({ "connection_mode": "use_http", "probe_again": "true" }),
    ] {
        let mut session = start(&mut remote, true, false).await;
        page(&mut session, MENU).await;
        answer(
            &mut session,
            json!({ "uc.action": "configure_device" }),
            title,
        )
        .await;
        assert_eq!(
            SetupResult::Completed,
            last(&mut session, values.clone()).await
        );
        assert_eq!(Vec::<String>::new(), setup.manager.probes(), "{values}");
        assert_eq!(
            0,
            setup.network.own_probes.load(Ordering::Relaxed),
            "{values}"
        );
    }
}

/// A bad value on the configure page shows the page again with an error, and nothing is stored
/// until a valid answer comes.
#[tokio::test]
async fn configure_shows_the_page_again_for_a_bad_value() {
    let setup = Setup::start("configure-bad", &[configured()], Vec::new()).await;
    let mut remote = setup.remote().await;
    let title = "Configure Living Room";
    let mut session = start(&mut remote, true, true).await;
    page(&mut session, MENU).await;
    answer(
        &mut session,
        json!({ "uc.action": "configure_device" }),
        title,
    )
    .await;
    let again = answer(&mut session, json!({ "signal_poll_secs": "1" }), title).await;
    assert!(again.error_message().is_some(), "{:?}", again.raw());
    let again = answer(&mut session, json!({ "address": "avr.local:23" }), title).await;
    assert_eq!(
        Some(
            r#"Enter only an IP address or a host name, without a port or a path: "avr.local:23""#
        ),
        again.error_message()
    );
    let again = answer(&mut session, json!({ "address": "[fe80::1]" }), title).await;
    assert_eq!(
        Some(r#"A link-local IPv6 address needs a zone, for example fe80::1%eth0: "[fe80::1]""#),
        again.error_message()
    );
    assert_eq!(vec![configured()], setup.stored());
    let values = json!({ "volume_step": "1" });
    assert_eq!(SetupResult::Completed, last(&mut session, values).await);
    assert_eq!(VolumeStep::One, setup.stored()[0].volume_step);
}

/// A first setup gives a stored receiver with an empty id a new id: the receiver is stored again
/// with its MAC address as the id.
#[tokio::test]
async fn a_first_setup_gives_a_receiver_with_an_empty_id_a_new_one() {
    // With the kind of a serial number, the stored MAC address finds the receiver.
    let empty = DeviceConfig {
        id: String::new(),
        id_kind: IdKind::Serial,
        mac: Some("0005CD000001".into()),
        ..configured()
    };
    let setup = Setup::start("empty-id", &[empty], vec![living_room()]).await;
    let mut remote = setup.remote().await;
    let mut session = start(&mut remote, false, false).await;
    page(&mut session, CHOICE).await;
    let title = options_title(&living_room());
    answer(&mut session, json!({ "uc.choice": "0005CD000001" }), &title).await;
    let values = json!({ "connection_mode": "use_http" });
    assert_eq!(SetupResult::Completed, last(&mut session, values).await);
    let stored = setup.stored();
    assert_eq!(
        vec![("0005CD000001", IdKind::Mac)],
        stored
            .iter()
            .map(|cfg| (cfg.id.as_str(), cfg.id_kind))
            .collect::<Vec<_>>()
    );
}

/// A configure that is aborted on its page changes nothing, and the next configure works.
#[tokio::test]
async fn a_configure_after_an_aborted_one_works() {
    let setup = Setup::start("configure-abort", &[configured()], Vec::new()).await;
    let mut remote = setup.remote().await;
    let title = "Configure Living Room";
    let mut session = start(&mut remote, true, true).await;
    page(&mut session, MENU).await;
    answer(
        &mut session,
        json!({ "uc.action": "configure_device" }),
        title,
    )
    .await;
    session.abort().await.expect("abort");
    assert_eq!(vec![configured()], setup.stored());

    let mut session = start(&mut remote, true, false).await;
    page(&mut session, MENU).await;
    answer(
        &mut session,
        json!({ "uc.action": "configure_device" }),
        title,
    )
    .await;
    let values = json!({ "volume_step": "1" });
    assert_eq!(SetupResult::Completed, last(&mut session, values).await);
    let cfg = &setup.stored()[0];
    assert_eq!(VolumeStep::One, cfg.volume_step);
    assert_eq!("192.0.2.10", cfg.address);
}

/// When another receiver answers at the new IP address, the configure page comes again at once
/// with the error and no page in between, so the Remote keeps the entries of the user. The next
/// answer is read.
#[tokio::test]
async fn another_receiver_at_the_address_keeps_the_entries_of_the_page() {
    let setup = Setup::start("configure-entries", &[configured()], Vec::new()).await;
    setup
        .network
        .others
        .lock()
        .expect("lock")
        .push("192.0.2.30".into());
    let mut remote = setup.remote().await;
    let mut session = start(&mut remote, true, true).await;
    page(&mut session, MENU).await;
    let title = "Configure Living Room";
    let shown = answer(
        &mut session,
        json!({ "uc.action": "configure_device" }),
        title,
    )
    .await;
    let values = json!({ "address": "192.0.2.30", "volume_step": "1" });
    session.answer(values).await.expect("answered");
    let SetupStep::Page(again) = session.next().await.expect("a step") else {
        panic!("the result instead of the page");
    };
    assert_eq!(title, again.title(), "{:?}", again.raw());
    assert_eq!(
        Some("Another receiver answers at 192.0.2.30"),
        again.error_message()
    );
    assert_eq!(shown.field_ids(), again.field_ids());
    assert_eq!(vec![configured()], setup.stored());
    let values = json!({ "address": "192.0.2.31", "volume_step": "1" });
    assert_eq!(SetupResult::Completed, last(&mut session, values).await);
    let cfg = &setup.stored()[0];
    assert_eq!(
        ("192.0.2.31", VolumeStep::One),
        (cfg.address.as_str(), cfg.volume_step)
    );
}

/// A new receiver with its serial number as the id gets the cleaned and trimmed serial number as
/// the id, so both match.
#[tokio::test]
async fn a_new_receiver_with_a_serial_number_as_id_gets_the_cleaned_one() {
    let mut new = found("Old AVR", "192.0.2.50", "unused");
    new.mac = None;
    // `Info::stable_id` trims the serial number for the id.
    new.serial = Some(" SERIAL\n50 ".into());
    let setup = Setup::start("serial-id", &[], vec![new.clone()]).await;
    let mut remote = setup.remote().await;
    let mut session = start(&mut remote, false, false).await;
    // The choice has the id that the receiver is stored with.
    let choice = page(&mut session, CHOICE).await;
    assert_eq!(vec!["SERIAL50"], choice.items("uc.choice"));
    let title = options_title(&new);
    answer(&mut session, json!({ "uc.choice": "SERIAL50" }), &title).await;
    let values = json!({ "connection_mode": "use_http" });
    assert_eq!(SetupResult::Completed, last(&mut session, values).await);
    let cfg = &setup.stored()[0];
    assert_eq!(
        ("SERIAL50", IdKind::Serial, Some("SERIAL50")),
        (cfg.id.as_str(), cfg.id_kind, cfg.serial.as_deref())
    );
}

/// A configured receiver that is stored with its cleaned serial number is found again by a
/// search that gives the serial number with a control character: it keeps its id and names.
#[tokio::test]
async fn a_serial_number_with_a_control_character_finds_its_configured_receiver() {
    let old = DeviceConfig {
        id: "SERIAL60".into(),
        id_kind: IdKind::Serial,
        name: "Old AVR".into(),
        address: "192.0.2.60".into(),
        tuner_preset_names: vec!["FM 1".into()],
        ..test_cfg()
    };
    let mut again = found("Old AVR", "192.0.2.60", "unused");
    again.mac = None;
    again.serial = Some("SERIAL\n60".into());
    let setup = Setup::start("serial-again", &[old], vec![again.clone()]).await;
    let mut remote = setup.remote().await;
    let mut session = start(&mut remote, false, false).await;
    let choice = page(&mut session, CHOICE).await;
    assert_eq!(vec!["SERIAL60"], choice.items("uc.choice"));
    let title = options_title(&again);
    answer(&mut session, json!({ "uc.choice": "SERIAL60" }), &title).await;
    let values = json!({ "connection_mode": "use_http" });
    assert_eq!(SetupResult::Completed, last(&mut session, values).await);
    let cfg = &setup.stored()[0];
    assert_eq!(("SERIAL60", IdKind::Serial), (cfg.id.as_str(), cfg.id_kind));
    assert_eq!(vec!["FM 1".to_owned()], cfg.tuner_preset_names);
}

/// The page of a running probe shows. An abort there drops the probe and stores nothing.
#[tokio::test]
async fn an_abort_during_the_probe_drops_it() {
    let new = living_room();
    let setup = Setup::start("probe-abort", &[], vec![new.clone()]).await;
    let release = Arc::new(tokio::sync::Notify::new());
    let dropped = Arc::new(AtomicBool::new(false));
    *setup.network.held_probe.lock().expect("lock") =
        Some((Arc::clone(&release), Arc::clone(&dropped)));
    let mut remote = setup.remote().await;
    let mut session = start(&mut remote, false, false).await;
    page(&mut session, CHOICE).await;
    let title = options_title(&new);
    answer(&mut session, json!({ "uc.choice": "0005CD000001" }), &title).await;
    session.answer(json!({})).await.expect("answered");
    let SetupStep::Page(asking) = session.next().await.expect("a step") else {
        panic!("the result instead of the page");
    };
    assert_eq!(ASKING, asking.title());
    assert!(asking.is_confirmation());
    // The id `probing` is not sent to the Remote; the message tells the time of the probe.
    let message = &asking.raw()["require_user_action"]["confirmation"]["message1"]["en"];
    let message = message.as_str().expect("message");
    assert!(message.contains(pages::probe_time!()), "{message}");
    session.abort().await.expect("abort");
    until("the probe is dropped", || dropped.load(Ordering::Relaxed)).await;
    assert_eq!(Vec::<DeviceConfig>::new(), setup.stored());
    assert_eq!(1, setup.network.own_probes.load(Ordering::Relaxed));
}

/// A first setup of a configured receiver with a probe of its device actor: the stored
/// receiver has the new probe, and the setup opens no connection of its own.
#[tokio::test]
async fn a_first_setup_keeps_the_probe_of_the_device_actor() {
    let mut old = DeviceConfig {
        use_telnet: true,
        ..configured()
    };
    old.add_probe(complete_probe());
    let setup = Setup::start("first-actor-probe", &[old], vec![living_room()]).await;
    let probe = ProbeResult {
        complete: false,
        ..complete_probe()
    };
    setup
        .manager
        .answers
        .lock()
        .expect("lock")
        .push_back(HostProbe::Probed(Ok(probe)));
    let mut remote = setup.remote().await;
    let mut session = start(&mut remote, false, false).await;
    page(&mut session, CHOICE).await;
    let title = options_title(&living_room());
    answer(&mut session, json!({ "uc.choice": "0005CD000001" }), &title).await;
    assert_eq!(SetupResult::Completed, last(&mut session, json!({})).await);
    let cfg = &setup.stored()[0];
    let probe = cfg.probe().expect("probe");
    assert_eq!((2, false), (probe.number, probe.complete), "{cfg:?}");
    assert_eq!(0, setup.network.own_probes.load(Ordering::Relaxed));
}

/// Add a new receiver: a configured receiver that the search finds by another id (stored by
/// its serial number, found with its MAC address) is left out, and the page says so.
#[tokio::test]
async fn add_leaves_out_a_receiver_configured_by_another_id() {
    let old = DeviceConfig {
        id: "SERIAL-70".into(),
        id_kind: IdKind::Serial,
        name: "Den".into(),
        ..test_cfg()
    };
    let mut again = found("Den", "192.0.2.70", "0005CD000070");
    again.serial = Some("SERIAL-70".into());
    let setup = Setup::start("add-configured", std::slice::from_ref(&old), vec![again]).await;
    let mut remote = setup.remote().await;
    let mut session = start(&mut remote, true, false).await;
    page(&mut session, MENU).await;
    let none = answer(
        &mut session,
        json!({ "uc.action": "add" }),
        "No new receiver found",
    )
    .await;
    assert_eq!(
        Some("This receiver is configured already as Den."),
        none.error_message()
    );
    session.abort().await.expect("abort");
    assert_eq!(vec![old], setup.stored());
}

/// A receiver that cannot be read after the options page ends the setup, and nothing is
/// stored.
#[tokio::test]
async fn a_failed_identify_ends_the_setup() {
    let new = living_room();
    let setup = Setup::start("identify-fails", &[], vec![new.clone()]).await;
    setup.network.identify_fails.store(true, Ordering::Relaxed);
    let mut remote = setup.remote().await;
    let mut session = start(&mut remote, false, false).await;
    page(&mut session, CHOICE).await;
    let title = options_title(&new);
    answer(&mut session, json!({ "uc.choice": "0005CD000001" }), &title).await;
    let result = last(&mut session, json!({})).await;
    assert_eq!(SetupResult::Failed("TIMEOUT".into()), result);
    assert_eq!(Vec::<DeviceConfig>::new(), setup.stored());
}

/// A failed search ends the setup with the kind of its error.
#[tokio::test]
async fn a_failed_search_ends_the_setup() {
    let setup = Setup::start("search-fails", &[], vec![living_room()]).await;
    setup.network.search_fails.store(true, Ordering::Relaxed);
    let mut remote = setup.remote().await;
    let mut session = start(&mut remote, false, false).await;
    let SetupStep::Done(result) = after_asking(&mut session).await else {
        panic!("a page instead of the result");
    };
    assert_eq!(SetupResult::Failed("TIMEOUT".into()), result);
}

/// A probe of the device actor that fails, not for a main zone that is off: the setup goes on
/// without a new probe and opens no connection of its own.
#[tokio::test]
async fn a_failed_probe_of_the_device_actor_goes_on_without_a_probe() {
    let mut old = DeviceConfig {
        use_telnet: true,
        ..configured()
    };
    old.add_probe(complete_probe());
    let setup = Setup::start("actor-probe-fails", &[old], vec![living_room()]).await;
    setup
        .manager
        .answers
        .lock()
        .expect("lock")
        .push_back(HostProbe::Probed(Err(AvrError::NotConnected)));
    let mut remote = setup.remote().await;
    let mut session = start(&mut remote, false, false).await;
    page(&mut session, CHOICE).await;
    let title = options_title(&living_room());
    answer(&mut session, json!({ "uc.choice": "0005CD000001" }), &title).await;
    assert_eq!(SetupResult::Completed, last(&mut session, json!({})).await);
    let cfg = &setup.stored()[0];
    assert_eq!(Some(1), cfg.probe().map(|p| p.number), "{cfg:?}");
    assert_eq!(0, setup.network.own_probes.load(Ordering::Relaxed));
}

/// A receiver whose serial number has only control characters gets an empty id as a serial
/// number: the setup refuses it and stores nothing.
#[tokio::test]
async fn a_receiver_without_an_id_is_refused() {
    let mut new = found("Old AVR", "192.0.2.80", "unused");
    new.mac = None;
    new.serial = Some("\u{1b}".into());
    let setup = Setup::start("no-id", &[], vec![new.clone()]).await;
    let mut remote = setup.remote().await;
    let mut session = start(&mut remote, false, false).await;
    page(&mut session, CHOICE).await;
    let title = options_title(&new);
    answer(&mut session, json!({ "uc.choice": "192.0.2.80" }), &title).await;
    let values = json!({ "connection_mode": "use_http" });
    let result = last(&mut session, values).await;
    assert!(matches!(result, SetupResult::Failed(_)), "{result:?}");
    assert_eq!(Vec::<DeviceConfig>::new(), setup.stored());

    // With telnet the setup ends before the probe.
    let mut session = start(&mut remote, false, false).await;
    page(&mut session, CHOICE).await;
    answer(&mut session, json!({ "uc.choice": "192.0.2.80" }), &title).await;
    let values = json!({ "connection_mode": "use_telnet" });
    let result = last(&mut session, values).await;
    assert!(matches!(result, SetupResult::Failed(_)), "{result:?}");
    assert_eq!(Vec::<DeviceConfig>::new(), setup.stored());
    assert_eq!(0, setup.network.own_probes.load(Ordering::Relaxed));
    assert_eq!(Vec::<String>::new(), setup.manager.probes());
    assert_eq!(Vec::<String>::new(), setup.manager.starts());
}

/// What the device actor stores while the probe waits stays: a first setup of a configured
/// receiver keeps the preset names that the actor stored meanwhile.
#[tokio::test]
async fn a_first_setup_keeps_what_the_actor_stored_during_the_probe() {
    let old = DeviceConfig {
        tuner_preset_names: vec!["FM 1".into()],
        ..configured()
    };
    let setup = Setup::start("probe-fresh", &[old], vec![living_room()]).await;
    let release = Arc::new(tokio::sync::Notify::new());
    let dropped = Arc::new(AtomicBool::new(false));
    *setup.network.held_probe.lock().expect("lock") =
        Some((Arc::clone(&release), Arc::clone(&dropped)));
    let mut remote = setup.remote().await;
    let mut session = start(&mut remote, false, false).await;
    page(&mut session, CHOICE).await;
    let title = options_title(&living_room());
    answer(&mut session, json!({ "uc.choice": "0005CD000001" }), &title).await;
    let values = json!({ "connection_mode": "use_telnet" });
    session.answer(values).await.expect("answered");
    let SetupStep::Page(probing) = session.next().await.expect("a step") else {
        panic!("the result instead of the page");
    };
    assert_eq!(ASKING, probing.title());
    setup
        .store
        .update("0005CD000001", |cfg| {
            cfg.tuner_preset_names = vec!["FM 2".into()];
        })
        .await
        .expect("stored");
    release.notify_one();
    let SetupStep::Done(result) = after_asking(&mut session).await else {
        panic!("a page instead of the result");
    };
    assert_eq!(SetupResult::Completed, result);
    let cfg = &setup.stored()[0];
    assert_eq!(vec!["FM 2".to_owned()], cfg.tuner_preset_names);
    assert!(cfg.probe().is_some(), "{cfg:?}");
}

/// The configure action refuses a configured receiver with an empty id before it asks the
/// receiver.
#[tokio::test]
async fn configure_refuses_a_receiver_without_an_id() {
    let empty = DeviceConfig {
        id: String::new(),
        ..configured()
    };
    let setup = Setup::start("configure-no-id", std::slice::from_ref(&empty), Vec::new()).await;
    let mut remote = setup.remote().await;
    let mut session = start(&mut remote, true, false).await;
    page(&mut session, MENU).await;
    let result = last(&mut session, json!({ "uc.action": "configure_device" })).await;
    assert!(matches!(result, SetupResult::Failed(_)), "{result:?}");
    assert!(setup.network.asked_tuner.lock().expect("lock").is_empty());
    assert_eq!(vec![empty], setup.stored());
}

/// The resolve of an entered host name and the identify of an entered address, on fake
/// receivers.
mod entered {
    use super::network::{
        Entered, Network, Receivers, StoredIds, TEST_RESOLVE, identify_entered, resolve_within,
    };
    use crate::test_support::{Fake, WAIT_LIMIT, plain_listener, test_builder};
    use std::time::Duration;

    /// The address of the fake receivers.
    pub(super) const FAKE_HOST: &str = "127.0.0.1";
    /// The host name of the tests that resolve names with [`resolve_to`].
    const HOST_NAME: &str = "receiver.test";
    /// The first IP address of [`HOST_NAME`].
    pub(super) const FIRST_IP: &str = "192.0.2.1";
    /// The second IP address of [`HOST_NAME`].
    const SECOND_IP: &str = "192.0.2.2";
    /// The third IP address of [`HOST_NAME`].
    const THIRD_IP: &str = "192.0.2.3";

    /// Each host name resolves to these IP addresses on this thread. Empty: no name can be
    /// resolved.
    fn resolve_to(ips: &[&str]) {
        let ips = ips.iter().map(|ip| (*ip).to_owned()).collect();
        TEST_RESOLVE.with(|slot| *slot.borrow_mut() = Some(ips));
    }

    /// The receivers on this thread answer on the HTTP port `first` for [`FIRST_IP`], and on
    /// `rest` for all other addresses.
    fn ports_by_address(first: u16, rest: u16) {
        ports_by_ip(&[(FIRST_IP, first)], rest);
    }

    /// Like [`ports_by_address`], with a port for each address in `ports` and `rest` for all
    /// other addresses.
    fn ports_by_ip(ports: &[(&'static str, u16)], rest: u16) {
        let ports = ports.to_vec();
        let setup: crate::device::discovery::TestBuilder = std::rc::Rc::new(move |host, _| {
            let port = ports
                .iter()
                .find(|(ip, _)| *ip == host)
                .map_or(rest, |(_, port)| *port);
            test_builder(port, 1, denon_marantz::Avr::builder(FAKE_HOST))
        });
        crate::device::discovery::TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(setup));
    }

    /// The ids of a receiver that is not the one of `Fake`.
    fn ids_of_another_receiver() -> StoredIds {
        StoredIds {
            serial: None,
            mac: Some("0123456789AC".into()),
        }
    }

    /// The ids of the receiver of `Fake`.
    fn ids_of_the_fake() -> StoredIds {
        StoredIds {
            serial: None,
            mac: Some("0123456789AB".into()),
        }
    }

    /// A port of the loopback address that takes connections and never answers. Abort the
    /// task to close it.
    async fn silent_port() -> (u16, tokio::task::JoinHandle<()>) {
        let (listener, port) = plain_listener(FAKE_HOST).await;
        let task = tokio::spawn(async move {
            #[expect(
                clippy::collection_is_never_read,
                reason = "keeps the connections open"
            )]
            let mut open = Vec::new();
            while let Ok((socket, _)) = listener.accept().await {
                open.push(socket);
            }
        });
        (port, task)
    }

    /// A port of the loopback address that closes each connection at once, so a request
    /// fails at once on all systems. A closed port does not do this on Windows, where a
    /// refused connect is tried again. Abort the task to close it.
    async fn closing_port() -> (u16, tokio::task::JoinHandle<()>) {
        let (listener, port) = plain_listener(FAKE_HOST).await;
        let task = tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                drop(socket);
            }
        });
        (port, task)
    }

    #[tokio::test]
    async fn a_host_name_skips_an_address_where_another_receiver_answers() {
        let other = Fake::start(true).await;
        // Another receiver answers at the first address, and nothing at the second one.
        ports_by_address(other.port(), 1);
        resolve_to(&[FIRST_IP, SECOND_IP]);
        let entered = resolve_within(HOST_NAME.into(), ids_of_another_receiver(), WAIT_LIMIT).await;
        let expected = Entered {
            address: SECOND_IP.into(),
            host: Some(HOST_NAME.into()),
        };
        assert_eq!(expected, entered);
    }

    #[tokio::test]
    async fn a_host_name_takes_the_address_without_a_result_at_the_time_limit() {
        let other = Fake::start(true).await;
        let (port, task) = silent_port().await;
        // Another receiver answers at the first address. The second one has no answer within
        // the limit, which is below the request time of the tests (500 ms).
        ports_by_address(other.port(), port);
        resolve_to(&[FIRST_IP, SECOND_IP]);
        let limit = Duration::from_millis(300);
        let entered = resolve_within(HOST_NAME.into(), ids_of_another_receiver(), limit).await;
        let expected = Entered {
            address: SECOND_IP.into(),
            host: Some(HOST_NAME.into()),
        };
        assert_eq!(expected, entered);
        task.abort();
    }

    #[tokio::test]
    async fn a_host_name_takes_a_failed_address_before_one_without_a_result() {
        let other = Fake::start(true).await;
        let (port, task) = silent_port().await;
        let (closing, closing_task) = closing_port().await;
        // Another receiver, a port that closes the connection, and no answer within the limit.
        ports_by_ip(&[(FIRST_IP, other.port()), (SECOND_IP, closing)], port);
        resolve_to(&[FIRST_IP, SECOND_IP, THIRD_IP]);
        let limit = Duration::from_millis(300);
        let entered = resolve_within(HOST_NAME.into(), ids_of_another_receiver(), limit).await;
        let expected = Entered {
            address: SECOND_IP.into(),
            host: Some(HOST_NAME.into()),
        };
        assert_eq!(expected, entered);
        closing_task.abort();
        task.abort();
    }

    #[tokio::test]
    async fn a_host_name_is_kept_as_the_address_if_other_receivers_answer_at_all_addresses() {
        let other = Fake::start(true).await;
        ports_by_address(other.port(), other.port());
        resolve_to(&[FIRST_IP, SECOND_IP]);
        let entered = resolve_within(HOST_NAME.into(), ids_of_another_receiver(), WAIT_LIMIT).await;
        let expected = Entered {
            address: HOST_NAME.into(),
            host: Some(HOST_NAME.into()),
        };
        assert_eq!(expected, entered);
        // A name that cannot be resolved is the address too.
        resolve_to(&[]);
        let entered = resolve_within(HOST_NAME.into(), ids_of_another_receiver(), WAIT_LIMIT).await;
        assert_eq!(expected, entered);
    }

    #[tokio::test]
    async fn the_addresses_of_a_host_name_get_one_time_limit() {
        let (port, task) = silent_port().await;
        ports_by_address(port, port);
        resolve_to(&[FIRST_IP, SECOND_IP]);
        // The identify of each address takes at least the request time of the tests (500 ms).
        let limit = Duration::from_millis(200);
        let Err(error) = identify_entered(HOST_NAME.into(), limit).await else {
            panic!("no error");
        };
        assert!(error.is_timeout(), "{error}");
        // The error of the limit, not of an address.
        let request = format!("identify {HOST_NAME}");
        assert_eq!(Some(request.as_str()), error.request());

        // The first address fails at once and the second one has no answer: the error of the
        // first address.
        let (closing, closing_task) = closing_port().await;
        ports_by_address(closing, port);
        let Err(error) = identify_entered(HOST_NAME.into(), limit).await else {
            panic!("no error");
        };
        closing_task.abort();
        assert!(error.is_network(), "{error}");
        assert_ne!(Some(request.as_str()), error.request(), "{error}");

        // Three addresses: a limit for each address would also try the third one.
        let tried = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let hosts = tried.clone();
        let setup: crate::device::discovery::TestBuilder = std::rc::Rc::new(move |host, _| {
            hosts.borrow_mut().push(host.to_owned());
            test_builder(port, 1, denon_marantz::Avr::builder(FAKE_HOST))
        });
        crate::device::discovery::TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(setup));
        resolve_to(&[FIRST_IP, SECOND_IP, THIRD_IP]);
        let ids = StoredIds {
            serial: None,
            mac: None,
        };
        let limit = Duration::from_millis(600);
        let entered = resolve_within(HOST_NAME.into(), ids, limit).await;
        // The same as when no address answers: the first one.
        let expected = Entered {
            address: FIRST_IP.into(),
            host: Some(HOST_NAME.into()),
        };
        assert_eq!(expected, entered);
        let tried = tried.borrow();
        assert!(tried.iter().any(|host| host == FIRST_IP), "{tried:?}");
        assert!(!tried.iter().any(|host| host == THIRD_IP), "{tried:?}");
        task.abort();
    }

    /// A host name that cannot be resolved is identified by the name.
    #[tokio::test]
    async fn identify_entered_takes_a_name_that_cannot_be_resolved() {
        let fake = Fake::start(true).await;
        ports_by_address(fake.port(), fake.port());
        resolve_to(&[]);
        let at = identify_entered(HOST_NAME.into(), WAIT_LIMIT)
            .await
            .expect("identified")
            .at;
        let expected = Entered {
            address: HOST_NAME.into(),
            host: Some(HOST_NAME.into()),
        };
        assert_eq!(expected, at);
    }

    /// Another receiver at the IP address is found. The receiver itself, a failed identify and
    /// no answer within the 2 s of the check are not another receiver.
    #[tokio::test]
    async fn other_receiver_at_finds_only_another_receiver() {
        let fake = Fake::start(true).await;
        ports_by_address(fake.port(), fake.port());
        assert!(
            Receivers
                .other_receiver_at(FIRST_IP, &ids_of_another_receiver())
                .await
        );
        assert!(
            !Receivers
                .other_receiver_at(FIRST_IP, &ids_of_the_fake())
                .await
        );
        let (closing, closing_task) = closing_port().await;
        ports_by_address(closing, closing);
        assert!(
            !Receivers
                .other_receiver_at(FIRST_IP, &ids_of_another_receiver())
                .await
        );
        closing_task.abort();
        let (silent, task) = silent_port().await;
        ports_by_address(silent, silent);
        assert!(
            !Receivers
                .other_receiver_at(FIRST_IP, &ids_of_another_receiver())
                .await
        );
        task.abort();
    }
}

/// The setup flow on the receivers of the network ([`Receivers`]), with a fake receiver at the
/// address of each receiver.
mod receivers {
    use super::entered::{FAKE_HOST, FIRST_IP};
    use super::{
        ADDRESS, ADVANCED, Info, MENU, Network, QuerySet, Receivers, Setup, SetupErrorKind,
        StoredIds, after_asking, answer, error_texts, last, page, start,
    };
    use crate::config_store::{DeviceConfig, IdKind, open_devices};
    use crate::device::discovery::{self, Identified, NotUsed, TEST_BUILDER, TestBuilder};
    use crate::test_support::{Fake, plain_listener, test_builder, test_cfg};
    use denon_marantz::ReceiverType;
    use serde_json::json;
    use ucr_integration_testing::{SetupPage, SetupResult, SetupSession, SetupStep};

    /// The setup flow keeps the futures of [`Receivers`] on the stack of the main thread, which
    /// is 1 MiB on Windows. A future that reads a receiver must be on the heap.
    ///
    /// The test build cannot see the future of the network search: it searches with a stub. The
    /// row "search" still checks that the search is on the heap, as a box has the same size for
    /// any future.
    #[test]
    fn the_futures_of_the_receivers_are_small() {
        const LIMIT: usize = 512;
        let ids = StoredIds::of(&test_cfg());
        let info = Info::new(String::new(), ReceiverType::AvrX2016, 8080);
        let sizes = [
            ("search", size_of_val(&Receivers.search())),
            (
                "at_address",
                size_of_val(&Receivers.at_address(String::new())),
            ),
            ("identify", size_of_val(&Receivers.identify(FAKE_HOST))),
            ("detect", size_of_val(&Receivers.detect(FAKE_HOST, true))),
            (
                "other_receiver_at",
                size_of_val(&Receivers.other_receiver_at(FIRST_IP, &ids)),
            ),
            (
                "resolve",
                size_of_val(&Receivers.resolve(String::new(), ids.clone())),
            ),
            (
                "probe",
                size_of_val(&Receivers.probe(FAKE_HOST, info, QuerySet::default(), "")),
            ),
        ];
        for (name, size) in sizes {
            assert!(size <= LIMIT, "{name}: {size} bytes");
        }
    }

    /// Each receiver on this thread is the fake receiver on the HTTP port `port`. With `old`, it
    /// also answers on the ports of the old receiver types, as an old receiver does.
    fn use_fake(port: u16, old: bool) {
        let setup: TestBuilder = std::rc::Rc::new(move |_, _| {
            let builder = test_builder(port, 1, denon_marantz::Avr::builder(FAKE_HOST));
            if old {
                builder.probes(&[(ReceiverType::AvrX, port), (ReceiverType::Avr, port)])
            } else {
                builder
            }
        });
        TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(setup));
    }

    /// Enters the address of the fake receiver in the advanced setup, and returns the next
    /// page.
    async fn enter_fake(session: &mut SetupSession<'_>) -> SetupPage {
        page(session, ADVANCED).await;
        answer(session, json!({ "uc.mode": "address" }), ADDRESS).await;
        let address = json!({ "uc.address": FAKE_HOST });
        session.answer(address).await.expect("answered");
        match after_asking(session).await {
            SetupStep::Page(page) => page,
            SetupStep::Done(result) => panic!("{result:?} instead of a page"),
        }
    }

    /// Enters the address of the fake receiver, which must show its options page.
    async fn options_of_fake(session: &mut SetupSession<'_>) {
        let options = enter_fake(session).await;
        let title = options.title();
        assert!(
            title.starts_with("Options for ") && title.ends_with(" - 127.0.0.1)"),
            "{title}"
        );
    }

    /// A receiver that cannot be used is not read. The log reason says why, and the setup error
    /// has a text for the user.
    #[tokio::test]
    async fn the_reason_is_given_when_a_receiver_cannot_be_used() {
        use error_texts::{NO_ID, NOT_PROVEN};
        let cases = [
            (
                Fake::start_busy().await,
                NotUsed::TypeNotProven,
                "the answers do not prove the receiver type",
                NOT_PROVEN,
            ),
            (
                Fake::start_without_description().await,
                NotUsed::NoDescription,
                "the receiver did not send its description",
                NOT_PROVEN,
            ),
            (
                Fake::start_without_mac().await,
                NotUsed::NoMac,
                "the receiver gave no MAC address",
                NO_ID,
            ),
            (
                Fake::start_old_with_empty_serial().await,
                NotUsed::NoSerial,
                "the receiver gave no serial number",
                NO_ID,
            ),
        ];
        for (fake, not_used, reason, text) in cases {
            use_fake(fake.port(), true);
            let avr = discovery::identify(FAKE_HOST, None)
                .await
                .expect("identify");
            assert_eq!(Err(not_used), Identified::new(&avr).map(|_| ()));
            assert_eq!(reason, not_used.reason());
            let error = Receivers.identify(FAKE_HOST).await.expect_err("not used");
            assert_eq!(SetupErrorKind::Other, error.kind(), "{reason}");
            let text = ucr_integration::Text::en(text);
            assert_eq!(Some(&text), error.message(), "{reason}");
        }
        assert_eq!("the receiver gave no id", NotUsed::NoId.reason());
        let error = super::not_used(NotUsed::NoId);
        assert_eq!(SetupErrorKind::Other, error.kind());
        assert_eq!(Some(&ucr_integration::Text::en(NO_ID)), error.message());
    }

    /// An old receiver without a MAC address gets its serial number as the id.
    #[tokio::test]
    async fn an_old_receiver_gets_its_serial_number_as_id() {
        let fake = Fake::start_old().await;
        use_fake(fake.port(), true);
        let id = Receivers.identify(FAKE_HOST).await.expect("identified");
        assert_eq!(
            ("XXX", IdKind::Serial, Some("XXX"), None),
            (
                id.id.as_str(),
                id.id_kind,
                id.serial.as_deref(),
                id.mac.as_deref()
            )
        );
    }

    /// An old receiver with a control character in its serial number is stored with the cleaned
    /// serial number as the id and as the serial number, and the file loads again.
    #[tokio::test]
    async fn a_serial_number_with_a_control_character_is_stored_cleaned() {
        let fake = Fake::start_old_with_serial("XX\u{2028}X").await;
        use_fake(fake.port(), true);
        let setup = Setup::start_on("real-control-serial", &[], Receivers).await;
        let mut remote = setup.remote().await;
        let mut session = start(&mut remote, false, true).await;
        options_of_fake(&mut session).await;
        let values = json!({ "connection_mode": "use_http" });
        assert_eq!(SetupResult::Completed, last(&mut session, values).await);
        let cfg = &setup.stored()[0];
        assert_eq!(
            ("XXX", IdKind::Serial, Some("XXX")),
            (cfg.id.as_str(), cfg.id_kind, cfg.serial.as_deref())
        );
        let loaded = open_devices(&setup.dir).await.expect("store").all();
        assert_eq!(
            vec!["XXX"],
            loaded.iter().map(|c| c.id.as_str()).collect::<Vec<_>>()
        );
    }

    /// An old receiver whose serial number has only a control character gets an empty id: the
    /// setup fails before a probe, and nothing is stored. DEL is used because XML does not allow
    /// most other control characters, and white space would be no serial number.
    #[tokio::test]
    async fn a_receiver_without_an_id_is_not_added() {
        let fake = Fake::start_old_with_serial("\u{7f}").await;
        let port = fake.port();
        // A probe would connect to this telnet port.
        let (telnet, telnet_port) = plain_listener(FAKE_HOST).await;
        let builder: TestBuilder = std::rc::Rc::new(move |_, _| {
            test_builder(port, telnet_port, denon_marantz::Avr::builder(FAKE_HOST))
                .probes(&[(ReceiverType::AvrX, port), (ReceiverType::Avr, port)])
        });
        TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(builder));
        let setup = Setup::start_on("real-no-id", &[], Receivers).await;
        let mut remote = setup.remote().await;
        let mut session = start(&mut remote, false, true).await;
        options_of_fake(&mut session).await;
        let values = json!({ "connection_mode": "use_telnet" });
        let result = last(&mut session, values).await;
        assert_eq!(SetupResult::Failed("OTHER".into()), result);
        assert_eq!(Vec::<DeviceConfig>::new(), setup.stored());
        // A connect of a probe would be done before the result: the system accepts it without
        // the listener.
        let probed =
            std::future::poll_fn(|cx| std::task::Poll::Ready(telnet.poll_accept(cx).is_ready()))
                .await;
        assert!(!probed, "a probe connected");
    }

    /// A receiver that does not give its description is not found at its address: the address
    /// page shows again, and nothing is stored.
    #[tokio::test]
    async fn a_receiver_without_its_description_is_not_added() {
        let fake = Fake::start_without_description().await;
        use_fake(fake.port(), false);
        let setup = Setup::start_on("real-no-description", &[], Receivers).await;
        let mut remote = setup.remote().await;
        let mut session = start(&mut remote, false, true).await;
        let again = enter_fake(&mut session).await;
        assert_eq!(ADDRESS, again.title());
        assert_eq!(Some("No receiver was found."), again.error_message());
        session.abort().await.expect("abort");
        assert_eq!(Vec::<DeviceConfig>::new(), setup.stored());
    }

    /// A receiver with an empty serial number is stored by its MAC address.
    #[tokio::test]
    async fn a_receiver_without_a_serial_number_is_added_by_its_mac_address() {
        let fake = Fake::start_with_empty_serial().await;
        use_fake(fake.port(), false);
        let setup = Setup::start_on("real-no-serial", &[], Receivers).await;
        let mut remote = setup.remote().await;
        let mut session = start(&mut remote, false, true).await;
        options_of_fake(&mut session).await;
        let values = json!({ "connection_mode": "use_http" });
        assert_eq!(SetupResult::Completed, last(&mut session, values).await);
        let cfg = &setup.stored()[0];
        assert_eq!(
            ("0123456789AB", IdKind::Mac, None),
            (cfg.id.as_str(), cfg.id_kind, cfg.serial.as_deref())
        );
    }

    /// The configure page saves a new IP address where a receiver answers that cannot be compared:
    /// it gives only a MAC address, and only a serial number is stored.
    #[tokio::test]
    async fn the_options_save_an_ip_address_of_a_receiver_that_cannot_be_compared() {
        let fake = Fake::start_with_empty_serial().await;
        use_fake(fake.port(), false);
        let old = DeviceConfig {
            address: "192.0.2.6".into(),
            ..test_cfg()
        };
        let setup = Setup::start_on(
            "real-configure-unknown",
            std::slice::from_ref(&old),
            Receivers,
        )
        .await;
        let mut remote = setup.remote().await;
        let mut session = start(&mut remote, true, true).await;
        page(&mut session, MENU).await;
        let action = json!({ "uc.action": "configure_device" });
        answer(&mut session, action, "Configure AVR").await;
        let values = json!({ "address": FIRST_IP, "probe_again": "false" });
        assert_eq!(SetupResult::Completed, last(&mut session, values).await);
        let cfg = &setup.stored()[0];
        assert_eq!(
            (FIRST_IP, None, None),
            (cfg.address.as_str(), cfg.host.as_deref(), cfg.mac())
        );
        // The receiver answered: the address was not saved for lack of an answer.
        assert!(fake.description_reads() > 0, "the receiver was not asked");
    }
}

/// Property tests of the address and option fields.
mod fields {
    use super::{Options, VolumeStep, parse_address};
    use crate::config_store::{MAX_ADDRESS_LEN, MIN_SIGNAL_SECS, is_ip};
    use crate::logging;
    use crate::setup::ADDRESS_ECHO_LEN;
    use crate::setup::pages::MAX_SIGNAL_POLL_SECS;
    use proptest::prelude::*;
    use std::net::Ipv6Addr;
    use ucr_integration::setup::InputValues;

    /// Text of white space around an address.
    const PAD: &str = "[ \\t\\r\\n]{0,2}";

    /// A name of an option field of a setup page, or a name that no page has.
    fn option_name() -> impl Strategy<Value = String> {
        prop_oneof![
            Just("show_all_inputs"),
            Just("manufacturer"),
            Just("connection_mode"),
            Just("is_dirac_supported"),
            Just("has_tuner"),
            Just("signal_poll_secs"),
            Just("volume_step"),
            Just("other"),
        ]
        .prop_map(str::to_owned)
    }

    proptest! {
        #[test]
        fn parse_address_never_panics(
            value in proptest::option::of(prop_oneof![
                "\\PC{0,40}",
                "[a-z0-9.:/%\\[\\] ]{0,300}",
                // With control characters and line separators.
                "[a-z0-9.:\\x00-\\x1f\\x7f-\\u{9f}\\u{2028}\\u{2029}]{0,40}",
            ]),
        ) {
            match parse_address(value.as_deref()) {
                Ok(Some(address)) => {
                    prop_assert!(!address.is_empty());
                    prop_assert!(address.len() <= MAX_ADDRESS_LEN);
                    prop_assert!(!address.contains(char::is_whitespace));
                    prop_assert!(!address.contains(char::is_control));
                    prop_assert!(!address.contains(['/', '[', ']']));
                    prop_assert!(!address.contains(':') || is_ip(&address));
                    // A link-local address has a zone: it is not an `Ipv6Addr` text.
                    prop_assert!(
                        !address
                            .parse::<Ipv6Addr>()
                            .is_ok_and(|ip| ip.is_unicast_link_local())
                    );
                }
                Ok(None) => {}
                // Some text before the echo, and the cut text of the echo in quotes. An
                // escaped character takes at most 10 characters.
                Err(message) => {
                    prop_assert!(message.chars().count() <= 80 + 2 + 10 * ADDRESS_ECHO_LEN);
                    prop_assert!(!message.contains(logging::breaks_line));
                }
            }
        }

        #[test]
        fn options_read_never_panics_and_keeps_the_signal_time_in_range(
            values in proptest::collection::hash_map(
                option_name(),
                prop_oneof!["\\PC{0,12}", "[ 0-9]{0,6}", "true|false|denon|use_telnet", "0\\.5|1"],
                0..7,
            ),
            flags in any::<[bool; 7]>(),
            secs in prop_oneof![Just(0), MIN_SIGNAL_SECS..=MAX_SIGNAL_POLL_SECS],
            volume_step in proptest::sample::select(&[VolumeStep::Half, VolumeStep::One][..]),
        ) {
            let shown = Options {
                show_all_inputs: flags[0],
                is_denon: flags[1],
                use_telnet: flags[2],
                is_dirac_supported: flags[3],
                has_tuner: flags[4],
                tuner_unknown: flags[5],
                signal_poll_secs: secs,
                volume_step,
                signal_check: flags[6],
            };
            let input: InputValues =
                values.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
            match shown.read(&input) {
                Ok(read) => {
                    let secs_read = read.signal_poll_secs;
                    prop_assert!(
                        secs_read == 0
                            || (MIN_SIGNAL_SECS..=MAX_SIGNAL_POLL_SECS).contains(&secs_read)
                    );
                    if !values.contains_key("signal_poll_secs") {
                        prop_assert_eq!(secs, secs_read);
                    }
                    // A missing field keeps the step. Only the value `1` is 1 dB.
                    let step = match values.get("volume_step").map(String::as_str) {
                        None => volume_step,
                        Some("1") => VolumeStep::One,
                        Some(_) => VolumeStep::Half,
                    };
                    prop_assert_eq!(step, read.volume_step);
                }
                // Only the signal time can be refused.
                Err(message) => prop_assert!(values.contains_key("signal_poll_secs"), "{}", message),
            }
        }

        #[test]
        fn ipv4_address_round_trips(ip in any::<std::net::Ipv4Addr>(), before in PAD, after in PAD) {
            let text = format!("{before}{ip}{after}");
            prop_assert_eq!(Ok(Some(ip.to_string())), parse_address(Some(&text)));
        }

        #[test]
        fn ipv6_address_round_trips(
            ip in any::<Ipv6Addr>().prop_filter("link-local", |ip| !ip.is_unicast_link_local()),
            brackets in any::<bool>(),
            before in PAD,
            after in PAD,
        ) {
            let text = if brackets {
                format!("{before}[{ip}]{after}")
            } else {
                format!("{before}{ip}{after}")
            };
            prop_assert_eq!(Ok(Some(ip.to_string())), parse_address(Some(&text)));
        }

        #[test]
        fn a_link_local_address_round_trips_only_with_a_zone(
            // `fe80::/10`: the first 10 bits are fixed.
            low in any::<u128>().prop_map(|bits| bits >> 10),
            zone in "[a-z0-9]{1,8}",
            brackets in any::<bool>(),
            before in PAD,
            after in PAD,
        ) {
            let ip = Ipv6Addr::from_bits((0xfe80 << 112) | low);
            let wrap = |address: String| if brackets {
                format!("{before}[{address}]{after}")
            } else {
                format!("{before}{address}{after}")
            };
            let message = parse_address(Some(&wrap(ip.to_string()))).expect_err("no zone");
            prop_assert!(
                message.starts_with("A link-local IPv6 address needs a zone"),
                "{}",
                message
            );
            let with_zone = format!("{ip}%{zone}");
            prop_assert_eq!(
                Ok(Some(with_zone.clone())),
                parse_address(Some(&wrap(with_zone)))
            );
        }

        #[test]
        fn host_name_round_trips(
            host in "[a-z0-9]([a-z0-9-]{0,20}[a-z0-9])?(\\.[a-z0-9]{1,10}){0,3}",
            before in PAD,
            after in PAD,
        ) {
            let text = format!("{before}{host}{after}");
            prop_assert_eq!(Ok(Some(host)), parse_address(Some(&text)));
        }
    }
}
