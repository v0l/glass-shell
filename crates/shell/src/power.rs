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
    fn can_suspend(&self) -> zbus::Result<String>;
    fn can_reboot(&self) -> zbus::Result<String>;
    fn can_power_off(&self) -> zbus::Result<String>;
}

pub fn possible() -> Result<Vec<Logind>> {
    let bus = zbus::blocking::Connection::system().context("connect to the system bus")?;
    let login = LoginProxyBlocking::new(&bus)?;
    let context = "ask logind what it can do";
    let answers = [
        (Logind::Suspend, login.can_suspend().context(context)?),
        (Logind::Reboot, login.can_reboot().context(context)?),
        (Logind::PowerOff, login.can_power_off().context(context)?),
    ];
    Ok(answers
        .into_iter()
        .filter(|(_, answer)| matches!(answer.as_str(), "yes" | "challenge"))
        .map(|(action, _)| action)
        .collect())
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
