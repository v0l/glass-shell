mod common;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bar::bluetooth::{Backend, Id, Reply, Talk, Wanted};
use bar::bluez::Bluez;
use bar::state::{Hub, State};
use zbus::message::Header;
use zbus::zvariant::{ObjectPath, OwnedObjectPath};
use zbus::{Connection, fdo, interface};

const ADAPTER: &str = "/org/bluez/hci0";
const DEVICE: &str = "/org/bluez/hci0/dev_AA_BB_CC_DD_EE_FF";
const ADDRESS: &str = "AA:BB:CC:DD:EE:FF";

type Calls = Arc<Mutex<Vec<String>>>;
type Agent = Arc<Mutex<Option<OwnedObjectPath>>>;

struct Adapter {
    calls: Calls,
    powered: bool,
}

#[interface(name = "org.bluez.Adapter1")]
impl Adapter {
    fn start_discovery(&self) {
        self.calls.lock().unwrap().push("start discovery".into());
    }

    fn stop_discovery(&self) {
        self.calls.lock().unwrap().push("stop discovery".into());
    }

    fn set_discovery_filter(
        &self,
        _filter: std::collections::HashMap<String, zbus::zvariant::OwnedValue>,
    ) {
    }

    fn remove_device(&self, device: ObjectPath<'_>) {
        let call = format!("remove {device}");
        self.calls.lock().unwrap().push(call);
    }

    #[zbus(property)]
    fn address(&self) -> String {
        "00:11:22:33:44:55".into()
    }

    #[zbus(property)]
    fn alias(&self) -> String {
        "desk".into()
    }

    #[zbus(property)]
    fn powered(&self) -> bool {
        self.powered
    }

    #[zbus(property)]
    fn set_powered(&mut self, on: bool) {
        self.powered = on;
    }
}

struct Device {
    calls: Calls,
    agent: Agent,
    paired: bool,
    trusted: bool,
}

#[interface(name = "org.bluez.Device1")]
impl Device {
    async fn pair(
        &mut self,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<()> {
        let agent = self.agent.lock().unwrap().clone();
        let agent = agent.ok_or_else(|| fdo::Error::Failed("no agent".into()))?;
        let device = ObjectPath::try_from(DEVICE).unwrap();
        bus.call_method(
            header.sender().map(|s| s.to_owned()),
            agent.as_str(),
            Some("org.bluez.Agent1"),
            "RequestConfirmation",
            &(device, 1234u32),
        )
        .await
        .map_err(|e| fdo::Error::AuthFailed(e.to_string()))?;
        self.paired = true;
        Ok(())
    }

    fn connect(&self) {
        self.calls.lock().unwrap().push("connect".into());
    }

    fn disconnect(&self) {
        self.calls.lock().unwrap().push("disconnect".into());
    }

    #[zbus(property)]
    fn name(&self) -> String {
        "Headphones".into()
    }

    #[zbus(property)]
    fn paired(&self) -> bool {
        self.paired
    }

    #[zbus(property)]
    fn connected(&self) -> bool {
        false
    }

    #[zbus(property, name = "RSSI")]
    fn rssi(&self) -> i16 {
        -40
    }

    #[zbus(property)]
    fn trusted(&self) -> bool {
        self.trusted
    }

    #[zbus(property)]
    fn set_trusted(&mut self, on: bool) {
        self.trusted = on;
    }
}

struct Battery;

#[interface(name = "org.bluez.Battery1")]
impl Battery {
    #[zbus(property)]
    fn percentage(&self) -> u8 {
        55
    }
}

struct Agents(Agent);

#[interface(name = "org.bluez.AgentManager1")]
impl Agents {
    fn register_agent(&self, agent: OwnedObjectPath, _capability: &str) {
        *self.0.lock().unwrap() = Some(agent);
    }

    fn unregister_agent(&self, _agent: OwnedObjectPath) {}
}

#[test]
fn bluer_reads_pairs_and_manages_a_device_on_a_private_bus() {
    let (_bus, address) = common::private_bus();
    unsafe { std::env::set_var("DBUS_SYSTEM_BUS_ADDRESS", &address) };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let calls = Calls::default();
    let agent = Agent::default();
    let _daemon = runtime.block_on(async {
        zbus::connection::Builder::address(address.as_str())?
            .name("org.bluez")?
            .serve_at("/", fdo::ObjectManager)?
            .serve_at("/org/bluez", Agents(agent.clone()))?
            .serve_at(
                ADAPTER,
                Adapter {
                    calls: calls.clone(),
                    powered: false,
                },
            )?
            .serve_at(
                DEVICE,
                Device {
                    calls: calls.clone(),
                    agent: agent.clone(),
                    paired: false,
                    trusted: false,
                },
            )?
            .serve_at(DEVICE, Battery)?
            .build()
            .await
    });
    let _daemon = _daemon.unwrap();

    let hub = Hub::new(State::default());
    let talk = Talk::new(hub.clone());
    let bluez = Arc::new(Bluez::new(Some(talk.clone())).unwrap());
    let id = Id {
        adapter: "hci0".into(),
        address: ADDRESS.into(),
    };

    let radio = bluez.read().unwrap();
    let adapter = &radio.adapters[0];
    assert_eq!((adapter.name.as_str(), adapter.powered), ("hci0", false));
    let device = &radio.devices[0];
    assert_eq!(device.name.as_deref(), Some("Headphones"));
    assert_eq!((device.battery, device.paired), (Some(55), false));
    assert_eq!(*agent.lock().unwrap(), None);

    bluez.power("hci0", true).unwrap();
    assert!(bluez.read().unwrap().powered());

    let (pairing, target) = (bluez.clone(), id.clone());
    let pairing = std::thread::spawn(move || pairing.pair(&target));
    let started = Instant::now();
    while hub.snapshot().bt_prompt.is_none() {
        assert!(started.elapsed() < Duration::from_secs(10), "no prompt");
        std::thread::sleep(Duration::from_millis(10));
    }
    let prompt = hub.snapshot().bt_prompt.unwrap();
    assert_eq!(prompt.wanted, Wanted::Confirm(1234));
    talk.answer(Reply::Yes);
    pairing.join().unwrap().unwrap();
    assert!(bluez.read().unwrap().devices[0].paired);

    bluez.trust(&id, true).unwrap();
    assert!(bluez.read().unwrap().devices[0].trusted);
    bluez.connect(&id).unwrap();
    bluez.disconnect(&id).unwrap();
    bluez.scan("hci0", true).unwrap();
    assert!(bluez.read().unwrap().adapters[0].scanning);
    bluez.scan("hci0", false).unwrap();
    bluez.remove(&id).unwrap();
    let calls = calls.lock().unwrap().clone();
    for want in ["connect", "disconnect", "start discovery"] {
        assert!(calls.iter().any(|c| c == want), "{want} in {calls:?}");
    }
    assert!(calls.contains(&format!("remove {DEVICE}")), "{calls:?}");
}
