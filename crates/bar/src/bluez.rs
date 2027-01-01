use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use anyhow::{Context, Result};
use bluer::agent::{Agent, AgentHandle, ReqError, ReqResult};
use bluer::{Adapter, Address, Session};
use futures_lite::StreamExt;
use tokio::runtime::{Builder, Runtime};
use tokio::task::JoinHandle;

use crate::bluetooth::{Backend, Device, Id, Radio, Reply, Talk, Wanted};

pub struct Bluez {
    runtime: Runtime,
    session: Session,
    talk: Option<Arc<Talk>>,
    agent: Mutex<Option<AgentHandle>>,
    scans: Mutex<HashMap<String, JoinHandle<()>>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

struct Pending(Arc<Talk>);

impl Drop for Pending {
    fn drop(&mut self) {
        self.0.settle();
    }
}

async fn reply(talk: Arc<Talk>, device: Address, wanted: Wanted) -> ReqResult<Reply> {
    let receive = talk.question(&device.to_string(), wanted);
    let _pending = Pending(talk);
    match receive.await {
        Ok(Reply::No) => Err(ReqError::Rejected),
        Ok(reply) => Ok(reply),
        Err(_) => Err(ReqError::Canceled),
    }
}

async fn typed(talk: Arc<Talk>, device: Address, wanted: Wanted) -> ReqResult<String> {
    match reply(talk, device, wanted).await? {
        Reply::Text(text) => Ok(text.0.as_str().trim().to_string()),
        _ => Err(ReqError::Rejected),
    }
}

async fn agreed(talk: Arc<Talk>, device: Address, wanted: Wanted) -> ReqResult<()> {
    reply(talk, device, wanted).await.map(drop)
}

fn agent(talk: &Arc<Talk>) -> Agent {
    let (pin, passkey) = (talk.clone(), talk.clone());
    let (confirm, authorize) = (talk.clone(), talk.clone());
    let (show_pin, show_passkey) = (talk.clone(), talk.clone());
    Agent {
        request_pin_code: Some(Box::new(move |r| {
            Box::pin(typed(pin.clone(), r.device, Wanted::Pin))
        })),
        request_passkey: Some(Box::new(move |r| {
            let typed = typed(passkey.clone(), r.device, Wanted::Passkey);
            Box::pin(async move { typed.await?.parse().map_err(|_| ReqError::Rejected) })
        })),
        request_confirmation: Some(Box::new(move |r| {
            let wanted = Wanted::Confirm(r.passkey);
            Box::pin(agreed(confirm.clone(), r.device, wanted))
        })),
        request_authorization: Some(Box::new(move |r| {
            Box::pin(agreed(authorize.clone(), r.device, Wanted::Authorize))
        })),
        display_pin_code: Some(Box::new(move |r| {
            show_pin.show(&r.device.to_string(), Wanted::Show(r.pincode));
            Box::pin(async { Ok(()) })
        })),
        display_passkey: Some(Box::new(move |r| {
            let code = format!("{:06}", r.passkey);
            show_passkey.show(&r.device.to_string(), Wanted::Show(code));
            Box::pin(async { Ok(()) })
        })),
        ..Agent::default()
    }
}

impl Bluez {
    pub fn new(talk: Option<Arc<Talk>>) -> Result<Bluez> {
        let runtime = Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .context("start the Bluetooth runtime")?;
        let session = runtime.block_on(Session::new()).context("BlueZ")?;
        Ok(Bluez {
            runtime,
            session,
            talk,
            agent: Mutex::default(),
            scans: Mutex::default(),
        })
    }

    fn with<T>(&self, work: impl AsyncFnOnce() -> bluer::Result<T>) -> Result<T> {
        self.runtime.block_on(work()).context("BlueZ")
    }

    fn adapter(&self, name: &str) -> Result<Adapter> {
        self.session.adapter(name).context("BlueZ")
    }

    fn device(&self, id: &Id) -> Result<bluer::Device> {
        let address: Address = id.address.parse().context("device address")?;
        self.adapter(&id.adapter)?.device(address).context("BlueZ")
    }

    fn register(&self) -> Result<()> {
        let mut held = lock(&self.agent);
        if let (None, Some(talk)) = (held.as_ref(), &self.talk) {
            *held = Some(self.with(async || self.session.register_agent(agent(talk)).await)?);
        }
        Ok(())
    }
}

async fn device(adapter: &Adapter, address: Address) -> bluer::Result<Device> {
    let device = adapter.device(address)?;
    Ok(Device {
        adapter: adapter.name().into(),
        address: address.to_string(),
        name: device.name().await?,
        paired: device.is_paired().await?,
        trusted: device.is_trusted().await?,
        connected: device.is_connected().await?,
        battery: device.battery_percentage().await?,
        rssi: device.rssi().await?,
    })
}

impl Backend for Bluez {
    fn read(&self) -> Result<Radio> {
        self.with(async || {
            let mut radio = Radio::default();
            for name in self.session.adapter_names().await? {
                let adapter = self.session.adapter(&name)?;
                radio.adapters.push(crate::bluetooth::Adapter {
                    alias: adapter.alias().await?,
                    address: adapter.address().await?.to_string(),
                    powered: adapter.is_powered().await?,
                    scanning: lock(&self.scans)
                        .get(&name)
                        .is_some_and(|s| !s.is_finished()),
                    name,
                });
                for address in adapter.device_addresses().await? {
                    match device(&adapter, address).await {
                        Ok(seen) => radio.devices.push(seen),
                        Err(e) => log::debug!("bluetooth: {address} went away: {e}"),
                    }
                }
            }
            Ok(radio)
        })
    }

    fn power(&self, adapter: &str, on: bool) -> Result<()> {
        let adapter = self.adapter(adapter)?;
        self.with(async || adapter.set_powered(on).await)
    }

    fn scan(&self, adapter: &str, on: bool) -> Result<()> {
        if let Some(scan) = lock(&self.scans).remove(adapter) {
            scan.abort();
        }
        if on {
            let found = self.adapter(adapter)?;
            let task = self.with(async || {
                let mut events = Box::pin(found.discover_devices().await?);
                Ok(tokio::spawn(async move {
                    while events.next().await.is_some() {}
                }))
            })?;
            lock(&self.scans).insert(adapter.into(), task);
        }
        Ok(())
    }

    fn pair(&self, id: &Id) -> Result<()> {
        self.register()?;
        let device = self.device(id)?;
        self.with(async || device.pair().await)
    }

    fn connect(&self, id: &Id) -> Result<()> {
        let device = self.device(id)?;
        self.with(async || device.connect().await)
    }

    fn disconnect(&self, id: &Id) -> Result<()> {
        let device = self.device(id)?;
        self.with(async || device.disconnect().await)
    }

    fn trust(&self, id: &Id, on: bool) -> Result<()> {
        let device = self.device(id)?;
        self.with(async || device.set_trusted(on).await)
    }

    fn remove(&self, id: &Id) -> Result<()> {
        let device = self.device(id)?;
        let adapter = self.adapter(&id.adapter)?;
        self.with(async || adapter.remove_device(device.address()).await)
    }
}
