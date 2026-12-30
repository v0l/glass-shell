use anyhow::{Context, Result};
use zbus::Connection;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Logind {
    Suspend,
    Reboot,
    PowerOff,
}

impl Logind {
    pub fn label(self) -> &'static str {
        match self {
            Logind::Suspend => "Suspend",
            Logind::Reboot => "Reboot",
            Logind::PowerOff => "Shut down",
        }
    }
}

#[zbus::proxy(
    interface = "org.freedesktop.login1.Manager",
    default_service = "org.freedesktop.login1",
    default_path = "/org/freedesktop/login1"
)]
trait Login {
    fn suspend(&self, interactive: bool) -> zbus::Result<()>;
    fn reboot(&self, interactive: bool) -> zbus::Result<()>;
    fn power_off(&self, interactive: bool) -> zbus::Result<()>;
}

pub async fn ask(action: Logind) -> Result<()> {
    let bus = Connection::system()
        .await
        .context("connect to the system bus")?;
    let login = LoginProxy::new(&bus).await?;
    match action {
        Logind::Suspend => login.suspend(true).await,
        Logind::Reboot => login.reboot(true).await,
        Logind::PowerOff => login.power_off(true).await,
    }
    .with_context(|| format!("ask logind to {}", action.label().to_lowercase()))
}
