use std::sync::Arc;

use anyhow::{Context, Result};
use futures_lite::StreamExt;
use serde::Serialize;
use zbus::Connection;
use zbus::fdo::PropertiesProxy;

use crate::state::{Hub, Reading};

const SERVICE: &str = "org.freedesktop.UPower";
const DISPLAY: &str = "/org/freedesktop/UPower/devices/DisplayDevice";
const TYPE_BATTERY: u32 = 2;

#[zbus::proxy(
    interface = "org.freedesktop.UPower.Device",
    default_service = "org.freedesktop.UPower",
    default_path = "/org/freedesktop/UPower/devices/DisplayDevice"
)]
trait Device {
    #[zbus(property, name = "Type")]
    fn kind(&self) -> zbus::Result<u32>;
    #[zbus(property)]
    fn is_present(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn percentage(&self) -> zbus::Result<f64>;
    #[zbus(property)]
    fn state(&self) -> zbus::Result<u32>;
    #[zbus(property)]
    fn time_to_empty(&self) -> zbus::Result<i64>;
    #[zbus(property)]
    fn time_to_full(&self) -> zbus::Result<i64>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Flow {
    Charging,
    Discharging,
    Empty,
    Full,
    Waiting,
    Unknown,
}

impl Flow {
    pub fn of(state: u32) -> Flow {
        match state {
            1 => Flow::Charging,
            2 => Flow::Discharging,
            3 => Flow::Empty,
            4 => Flow::Full,
            5 | 6 => Flow::Waiting,
            _ => Flow::Unknown,
        }
    }

    pub fn words(self) -> &'static str {
        match self {
            Flow::Charging => "Charging",
            Flow::Discharging => "On battery",
            Flow::Empty => "Empty",
            Flow::Full => "Full",
            Flow::Waiting => "Plugged in, not charging",
            Flow::Unknown => "State unknown",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Battery {
    pub percent: u32,
    pub flow: Flow,
    pub seconds_left: Option<u64>,
}

impl Battery {
    pub fn remaining(&self) -> Option<String> {
        let s = self.seconds_left?;
        let what = match self.flow {
            Flow::Charging => "to full",
            _ => "left",
        };
        Some(format!("{}h {}m {what}", s / 3600, s % 3600 / 60))
    }
}

async fn reading(device: &DeviceProxy<'_>) -> Result<Option<Battery>> {
    let context = "read the UPower display device";
    if device.kind().await.context(context)? != TYPE_BATTERY
        || !device.is_present().await.context(context)?
    {
        return Ok(None);
    }
    let flow = Flow::of(device.state().await.context(context)?);
    let seconds = match flow {
        Flow::Charging => device.time_to_full().await.context(context)?,
        _ => device.time_to_empty().await.context(context)?,
    };
    Ok(Some(Battery {
        percent: device.percentage().await.context(context)?.round() as u32,
        flow,
        seconds_left: u64::try_from(seconds).ok().filter(|s| *s > 0),
    }))
}

async fn device(bus: &Connection) -> Result<DeviceProxy<'static>> {
    DeviceProxy::builder(bus)
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
        .await
        .context("reach UPower")
}

pub async fn read() -> Result<Option<Battery>> {
    let bus = Connection::system()
        .await
        .context("connect to the system bus")?;
    reading(&device(&bus).await?).await
}

async fn follow(hub: &Hub) -> Result<()> {
    let bus = Connection::system()
        .await
        .context("connect to the system bus")?;
    let device = device(&bus).await?;
    let properties = PropertiesProxy::builder(&bus)
        .destination(SERVICE)?
        .path(DISPLAY)?
        .build()
        .await?;
    let mut changes = properties.receive_properties_changed().await?;
    loop {
        let next = Reading::of(reading(&device).await);
        hub.update(|s| s.battery = next);
        changes.next().await.context("UPower stopped sending")?;
    }
}

pub async fn watch(hub: Arc<Hub>) {
    if let Err(e) = follow(&hub).await {
        log::warn!("battery: {e:#}");
        hub.update(|s| s.battery = Reading::Failed(format!("{e:#}")));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_left_reads_the_way_the_battery_is_going() {
        let battery = |flow, seconds_left| Battery {
            percent: 40,
            flow,
            seconds_left,
        };
        assert_eq!(
            battery(Flow::Discharging, Some(3700)).remaining().unwrap(),
            "1h 1m left"
        );
        assert_eq!(
            battery(Flow::Charging, Some(600)).remaining().unwrap(),
            "0h 10m to full"
        );
        assert_eq!(battery(Flow::Full, None).remaining(), None);
    }
}
