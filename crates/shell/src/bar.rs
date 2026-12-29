use std::time::Duration;

pub const NAME: &str = "io.github.v0l.GlassShell.Bar";
pub const PATH: &str = "/io/github/v0l/GlassShell/Bar";

pub fn light(item: &str, lasts: Duration) -> zbus::Result<()> {
    let bus = zbus::blocking::Connection::session()?;
    let proxy = zbus::blocking::Proxy::new(&bus, NAME, PATH, NAME)?;
    let millis = u32::try_from(lasts.as_millis()).unwrap_or(u32::MAX);
    proxy.call_noreply("Light", &(item, millis))
}
