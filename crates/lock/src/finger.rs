use std::time::Duration;

use anyhow::{Context, Result};
use async_io::Timer;
use futures_lite::{StreamExt, future, stream};
use zbus::zvariant::OwnedObjectPath;
use zbus::{Connection, proxy};

const RETRY: Duration = Duration::from_secs(2);

#[proxy(
    interface = "net.reactivated.Fprint.Manager",
    default_service = "net.reactivated.Fprint",
    default_path = "/net/reactivated/Fprint/Manager"
)]
trait Manager {
    fn get_default_device(&self) -> zbus::Result<OwnedObjectPath>;
}

#[proxy(
    interface = "net.reactivated.Fprint.Device",
    default_service = "net.reactivated.Fprint"
)]
trait Device {
    fn list_enrolled_fingers(&self, user: &str) -> zbus::Result<Vec<String>>;
    fn claim(&self, user: &str) -> zbus::Result<()>;
    fn release(&self) -> zbus::Result<()>;
    fn verify_start(&self, finger: &str) -> zbus::Result<()>;
    fn verify_stop(&self) -> zbus::Result<()>;
    #[zbus(signal)]
    fn verify_status(&self, result: &str, done: bool) -> zbus::Result<()>;
    #[zbus(property, name = "name")]
    fn model(&self) -> zbus::Result<String>;
    #[zbus(property, name = "scan-type")]
    fn scan_type(&self) -> zbus::Result<String>;
}

#[proxy(
    interface = "org.freedesktop.login1.Manager",
    default_service = "org.freedesktop.login1",
    default_path = "/org/freedesktop/login1"
)]
trait Login {
    #[zbus(signal)]
    fn prepare_for_sleep(&self, start: bool) -> zbus::Result<()>;
}

#[derive(Clone, Debug, PartialEq)]
pub enum Finger {
    Ready { swipe: bool },
    Matched,
    NoMatch,
    Again(String),
    Off(String),
}

#[derive(Debug)]
pub struct Reader {
    pub model: String,
    pub scan_type: String,
    pub fingers: Vec<String>,
}

async fn device(connection: &Connection) -> Result<DeviceProxy<'static>> {
    let path = ManagerProxy::new(connection)
        .await?
        .get_default_device()
        .await
        .context("no fingerprint reader")?;
    Ok(DeviceProxy::builder(connection).path(path)?.build().await?)
}

async fn enrolled(device: &DeviceProxy<'_>) -> Result<Vec<String>> {
    match device.list_enrolled_fingers("").await {
        Err(zbus::Error::MethodError(name, ..))
            if name.as_str() == "net.reactivated.Fprint.Error.NoEnrolledPrints" =>
        {
            Ok(Vec::new())
        }
        listed => listed.context("list the enrolled fingers"),
    }
}

pub fn reader() -> Result<Reader> {
    async_io::block_on(async {
        let connection = Connection::system().await.context("the system bus")?;
        let device = device(&connection).await?;
        Ok(Reader {
            model: device.model().await?,
            scan_type: device.scan_type().await?,
            fingers: enrolled(&device).await?,
        })
    })
}

enum Seen {
    Status(String, bool),
    Sleep(bool),
}

async fn start(device: &DeviceProxy<'_>) -> zbus::Result<()> {
    device.claim("").await?;
    if let Err(e) = device.verify_start("any").await {
        device.release().await?;
        return Err(e);
    }
    Ok(())
}

async fn stop(device: &DeviceProxy<'_>) {
    if let Err(e) = device.verify_stop().await {
        log::debug!("stop the fingerprint check: {e}");
    }
    if let Err(e) = device.release().await {
        log::debug!("release the fingerprint reader: {e}");
    }
}

async fn follow(tries: u32, post: &dyn Fn(Finger)) -> Result<()> {
    let connection = Connection::system().await.context("the system bus")?;
    let device = device(&connection).await?;
    let fingers = enrolled(&device).await?;
    if fingers.is_empty() {
        post(Finger::Off("no enrolled finger".into()));
        return Ok(());
    }
    let swipe = device.scan_type().await? == "swipe";
    log::info!("fingerprint reader ready with {fingers:?}");
    let statuses = device.receive_verify_status().await?.filter_map(|signal| {
        let args = signal.args().ok()?;
        Some(Seen::Status(args.result.to_string(), args.done))
    });
    let login = LoginProxy::new(&connection).await?;
    let sleeps = login
        .receive_prepare_for_sleep()
        .await?
        .filter_map(|signal| {
            let args = signal.args().ok()?;
            Some(Seen::Sleep(args.start))
        });
    let mut seen = std::pin::pin!(stream::or(sleeps, statuses));
    let mut left = tries;
    let (mut claimed, mut asleep) = (false, false);
    let mut refused = None;
    let mut retrying = false;
    loop {
        if !claimed && !asleep {
            match start(&device).await {
                Ok(()) => {
                    claimed = true;
                    if !std::mem::take(&mut retrying) {
                        post(Finger::Ready { swipe });
                    }
                }
                Err(e) => {
                    let why = e.to_string();
                    if refused.as_ref() != Some(&why) {
                        log::warn!("cannot use the fingerprint reader yet: {why}");
                        refused = Some(why);
                    }
                }
            }
        }
        let next = async { Some(seen.next().await) };
        let retry = async {
            if claimed || asleep {
                future::pending::<()>().await;
            }
            Timer::after(RETRY).await;
            None
        };
        let Some(next) = future::or(next, retry).await else {
            continue;
        };
        match next.context("the system bus closed")? {
            Seen::Sleep(true) => {
                log::info!("sleeping, releasing the fingerprint reader");
                if claimed {
                    stop(&device).await;
                }
                (claimed, asleep) = (false, true);
            }
            Seen::Sleep(false) => {
                log::info!("woke, using the fingerprint reader again");
                (asleep, left, retrying) = (false, tries, false);
            }
            Seen::Status(..) if !claimed => {}
            Seen::Status(result, done) => {
                log::info!("fingerprint: {result}");
                match result.as_str() {
                    "verify-match" => {
                        stop(&device).await;
                        post(Finger::Matched);
                        return Ok(());
                    }
                    "verify-no-match" => {
                        left -= 1;
                        stop(&device).await;
                        claimed = false;
                        if left == 0 {
                            post(Finger::Off("too many fingerprint tries".into()));
                            asleep = true;
                        } else {
                            post(Finger::NoMatch);
                            retrying = true;
                        }
                    }
                    _ if !done => post(Finger::Again(result)),
                    _ => {
                        stop(&device).await;
                        claimed = false;
                        left = left.saturating_sub(1);
                        asleep = left == 0;
                        post(Finger::Off(result));
                        Timer::after(RETRY).await;
                    }
                }
            }
        }
    }
}

pub fn watch(tries: u32, post: impl Fn(Finger)) {
    if let Err(e) = async_io::block_on(follow(tries, &post)) {
        log::warn!("no fingerprint unlock: {e:#}");
        post(Finger::Off(format!("{e:#}")));
    }
}
