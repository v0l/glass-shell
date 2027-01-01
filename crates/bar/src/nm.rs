use anyhow::{Context, Result};
use nmrs::{NetworkManager, WifiSecurity};
use tokio::runtime::{Builder, Runtime};

use crate::wifi::{Backend, Radio, Spot};

pub struct Nm {
    runtime: Runtime,
    manager: NetworkManager,
}

impl Nm {
    pub fn new() -> Result<Nm> {
        let runtime = Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .context("start the Wi-Fi runtime")?;
        let manager = runtime
            .block_on(NetworkManager::new())
            .context("NetworkManager")?;
        Ok(Nm { runtime, manager })
    }

    fn with<T>(&self, work: impl AsyncFnOnce(&NetworkManager) -> nmrs::Result<T>) -> Result<T> {
        self.runtime
            .block_on(work(&self.manager))
            .context("NetworkManager")
    }
}

impl Backend for Nm {
    fn read(&self) -> Result<Radio> {
        self.with(async |nm| {
            let state = nm.wifi_state().await?;
            let device = !nm.list_wifi_devices().await?.is_empty();
            let mut radio = Radio {
                device,
                enabled: state.enabled,
                hardware_enabled: state.hardware_enabled,
                networks: Vec::new(),
            };
            if !device || !state.enabled {
                return Ok(radio);
            }
            for seen in nm.list_networks(None).await? {
                let spot = Spot {
                    strength: seen.strength.unwrap_or(0),
                    secured: seen.secured,
                    enterprise: seen.is_eap,
                    known: seen.known,
                    active: seen.is_active,
                    ssid: seen.ssid,
                };
                match radio.networks.iter_mut().find(|s| s.ssid == spot.ssid) {
                    Some(old) => {
                        old.strength = old.strength.max(spot.strength);
                        old.active |= spot.active;
                        old.known |= spot.known;
                    }
                    None => radio.networks.push(spot),
                }
            }
            Ok(radio)
        })
    }

    fn scan(&self) -> Result<()> {
        self.with(async |nm| nm.scan_networks(None).await)
    }

    fn enable(&self, on: bool) -> Result<()> {
        self.with(async |nm| nm.set_wireless_enabled(on).await)
    }

    fn connect(&self, ssid: &str, password: Option<&str>) -> Result<()> {
        let secured = self.read()?.spot(ssid).is_none_or(|s| s.secured);
        self.with(async |nm| {
            let security = match password {
                None if !secured => WifiSecurity::Open,
                typed => WifiSecurity::WpaPsk {
                    psk: typed.unwrap_or_default().into(),
                },
            };
            nm.connect(ssid, None, security).await
        })
    }

    fn disconnect(&self) -> Result<()> {
        self.with(async |nm| nm.disconnect(None).await)
    }

    fn forget(&self, ssid: &str) -> Result<()> {
        self.with(async |nm| nm.forget(ssid).await)
    }
}
