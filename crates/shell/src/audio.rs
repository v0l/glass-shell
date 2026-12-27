use std::ffi::{CStr, CString};
use std::io::BufReader;
use std::os::unix::net::UnixStream;
use std::str::FromStr;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use pulseaudio::protocol::{self, ChannelVolume, Command, CommandReply, Volume};
use serde::Serialize;

const REPLY_TIMEOUT: Duration = Duration::from_secs(2);
const RETRY: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Device {
    pub name: String,
    pub description: String,
    pub percent: u32,
    pub muted: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Stream {
    pub index: u32,
    pub name: String,
    pub percent: u32,
    pub muted: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Audio {
    pub server: String,
    pub sinks: Vec<Device>,
    pub sources: Vec<Device>,
    pub streams: Vec<Stream>,
    pub default_sink: String,
    pub default_source: String,
}

impl Audio {
    pub fn sink(&self) -> Option<&Device> {
        self.sinks
            .iter()
            .find(|d| d.name == self.default_sink)
            .or_else(|| self.sinks.first())
    }

    pub fn level(&self, target: &Target) -> Option<(u32, bool)> {
        let of = |list: &[Device], name: &str| {
            list.iter()
                .find(|d| d.name == name)
                .map(|d| (d.percent, d.muted))
        };
        match target {
            Target::Sink(name) => of(&self.sinks, name),
            Target::Source(name) => of(&self.sources, name),
            Target::Stream(index) => self
                .streams
                .iter()
                .find(|s| s.index == *index)
                .map(|s| (s.percent, s.muted)),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum Target {
    Sink(String),
    Source(String),
    Stream(u32),
}

impl FromStr for Target {
    type Err = String;

    fn from_str(text: &str) -> Result<Target, String> {
        match text.split_once(':') {
            Some(("sink", name)) => Ok(Target::Sink(name.into())),
            Some(("source", name)) => Ok(Target::Source(name.into())),
            Some(("stream", index)) => index
                .parse()
                .map(Target::Stream)
                .map_err(|e| format!("stream index {index:?}: {e}")),
            _ => Err(format!(
                "{text:?} is not sink:NAME, source:NAME or stream:INDEX"
            )),
        }
    }
}

pub fn percent_of(volume: &ChannelVolume) -> u32 {
    let channels = volume.channels();
    if channels.is_empty() {
        return 0;
    }
    let sum: u64 = channels.iter().map(|v| u64::from(v.as_u32())).sum();
    let norm = u64::from(Volume::NORM.as_u32());
    let average = sum / channels.len() as u64;
    u32::try_from((average * 100 + norm / 2) / norm).unwrap_or(u32::MAX)
}

pub fn at_percent(volume: &ChannelVolume, percent: u32) -> ChannelVolume {
    let norm = u64::from(Volume::NORM.as_u32());
    let want = norm * u64::from(percent) / 100;
    let channels = volume.channels();
    let loudest = channels
        .iter()
        .map(|v| u64::from(v.as_u32()))
        .max()
        .unwrap_or(0);
    let mut out = ChannelVolume::empty();
    for v in channels {
        let raw = match loudest {
            0 => want,
            top => u64::from(v.as_u32()) * want / top,
        };
        out.push(Volume::from_u32_clamped(
            u32::try_from(raw).unwrap_or(u32::MAX),
        ));
    }
    out
}

fn text(value: &CStr) -> String {
    value.to_string_lossy().into_owned()
}

const COOKIE_BYTES: usize = 256;

fn cookie(found: Option<Vec<u8>>) -> Vec<u8> {
    let mut cookie = found.unwrap_or_default();
    cookie.resize(COOKIE_BYTES, 0);
    cookie
}

struct Pulse {
    sock: BufReader<UnixStream>,
    version: u16,
    seq: u32,
}

impl Pulse {
    fn connect(client: &CStr, timeout: Option<Duration>) -> Result<Pulse> {
        let path = pulseaudio::socket_path_from_env().context("no PulseAudio socket")?;
        let sock =
            UnixStream::connect(&path).with_context(|| format!("connect to {}", path.display()))?;
        sock.set_read_timeout(Some(REPLY_TIMEOUT))?;
        let cookie = cookie(pulseaudio::cookie_path_from_env().and_then(|p| std::fs::read(p).ok()));
        let mut pulse = Pulse {
            sock: BufReader::new(sock),
            version: protocol::MAX_VERSION,
            seq: 0,
        };
        let auth: protocol::AuthReply = pulse.ask(Command::Auth(protocol::AuthParams {
            version: protocol::MAX_VERSION,
            supports_shm: false,
            supports_memfd: false,
            cookie,
        }))?;
        pulse.version = pulse.version.min(auth.version);
        let mut props = protocol::Props::new();
        props.set(protocol::Prop::ApplicationName, client);
        let _: protocol::SetClientNameReply = pulse.ask(Command::SetClientName(props))?;
        pulse.sock.get_ref().set_read_timeout(timeout)?;
        Ok(pulse)
    }

    fn send(&mut self, command: &Command) -> Result<()> {
        self.seq += 1;
        protocol::write_command_message(self.sock.get_mut(), self.seq, command, self.version)
            .context("send to the sound server")
    }

    fn ask<T: CommandReply>(&mut self, command: Command) -> Result<T> {
        self.send(&command)?;
        let (_, reply) = protocol::read_reply_message::<T>(&mut self.sock, self.version)
            .context("read from the sound server")?;
        Ok(reply)
    }

    fn tell(&mut self, command: Command) -> Result<()> {
        self.send(&command)?;
        protocol::read_ack_message(&mut self.sock).context("the sound server refused")?;
        Ok(())
    }

    fn sinks(&mut self) -> Result<Vec<protocol::SinkInfo>> {
        self.ask(Command::GetSinkInfoList)
    }

    fn sources(&mut self) -> Result<Vec<protocol::SourceInfo>> {
        self.ask(Command::GetSourceInfoList)
    }

    fn streams(&mut self) -> Result<Vec<protocol::SinkInputInfo>> {
        self.ask(Command::GetSinkInputInfoList)
    }

    fn audio(&mut self) -> Result<Audio> {
        let server: protocol::ServerInfo = self.ask(Command::GetServerInfo)?;
        let device = |name: &CStr, description: Option<&CString>, volume, muted| Device {
            name: text(name),
            description: description.map_or_else(|| text(name), |d| text(d)),
            percent: percent_of(volume),
            muted,
        };
        Ok(Audio {
            server: server.server_name.as_deref().map(text).unwrap_or_default(),
            default_sink: server
                .default_sink_name
                .as_deref()
                .map(text)
                .unwrap_or_default(),
            default_source: server
                .default_source_name
                .as_deref()
                .map(text)
                .unwrap_or_default(),
            sinks: self
                .sinks()?
                .iter()
                .map(|s| device(&s.name, s.description.as_ref(), &s.cvolume, s.muted))
                .collect(),
            sources: self
                .sources()?
                .iter()
                .filter(|s| s.monitor_of_sink_index.is_none())
                .map(|s| device(&s.name, s.description.as_ref(), &s.cvolume, s.muted))
                .collect(),
            streams: self
                .streams()?
                .iter()
                .filter(|s| s.has_volume)
                .map(|s| Stream {
                    index: s.index,
                    name: s
                        .props
                        .get(protocol::Prop::ApplicationName)
                        .map(|b| {
                            String::from_utf8_lossy(b)
                                .trim_end_matches('\0')
                                .to_string()
                        })
                        .unwrap_or_else(|| text(&s.name)),
                    percent: percent_of(&s.cvolume),
                    muted: s.muted,
                })
                .collect(),
        })
    }

    fn volume_of(&mut self, target: &Target) -> Result<(ChannelVolume, bool)> {
        let found = match target {
            Target::Sink(name) => self
                .sinks()?
                .into_iter()
                .find(|s| text(&s.name) == *name)
                .map(|s| (s.cvolume, s.muted)),
            Target::Source(name) => self
                .sources()?
                .into_iter()
                .find(|s| text(&s.name) == *name)
                .map(|s| (s.cvolume, s.muted)),
            Target::Stream(index) => self
                .streams()?
                .into_iter()
                .find(|s| s.index == *index)
                .map(|s| (s.cvolume, s.muted)),
        };
        found.ok_or_else(|| anyhow!("no audio target {target:?}"))
    }
}

fn name(value: &str) -> Result<CString> {
    CString::new(value).context("audio device name")
}

pub fn read(client: &CStr) -> Result<Audio> {
    Pulse::connect(client, Some(REPLY_TIMEOUT))?.audio()
}

pub fn set_volume(client: &CStr, target: &Target, percent: u32) -> Result<()> {
    let mut pulse = Pulse::connect(client, Some(REPLY_TIMEOUT))?;
    let (current, _) = pulse.volume_of(target)?;
    let volume = at_percent(&current, percent);
    let command = match target {
        Target::Sink(n) => Command::SetSinkVolume(protocol::SetDeviceVolumeParams {
            device_index: None,
            device_name: Some(name(n)?),
            volume,
        }),
        Target::Source(n) => Command::SetSourceVolume(protocol::SetDeviceVolumeParams {
            device_index: None,
            device_name: Some(name(n)?),
            volume,
        }),
        Target::Stream(index) => Command::SetSinkInputVolume(protocol::SetStreamVolumeParams {
            index: *index,
            volume,
        }),
    };
    pulse.tell(command)
}

pub fn toggle_mute(client: &CStr, target: &Target) -> Result<()> {
    let mut pulse = Pulse::connect(client, Some(REPLY_TIMEOUT))?;
    let (_, muted) = pulse.volume_of(target)?;
    let mute = !muted;
    let command = match target {
        Target::Sink(n) => Command::SetSinkMute(protocol::SetDeviceMuteParams {
            device_index: None,
            device_name: Some(name(n)?),
            mute,
        }),
        Target::Source(n) => Command::SetSourceMute(protocol::SetDeviceMuteParams {
            device_index: None,
            device_name: Some(name(n)?),
            mute,
        }),
        Target::Stream(index) => Command::SetSinkInputMute(protocol::SetStreamMuteParams {
            index: *index,
            mute,
        }),
    };
    pulse.tell(command)
}

pub fn set_default(client: &CStr, target: &Target) -> Result<()> {
    let command = match target {
        Target::Sink(n) => Command::SetDefaultSink(name(n)?),
        Target::Source(n) => Command::SetDefaultSource(name(n)?),
        Target::Stream(_) => bail!("a stream cannot be the default device"),
    };
    Pulse::connect(client, Some(REPLY_TIMEOUT))?.tell(command)
}

pub fn follow(client: &CStr, mut seen: impl FnMut(Audio)) -> Result<()> {
    let mut events = Pulse::connect(client, None)?;
    let mask = protocol::SubscriptionMask::SINK
        | protocol::SubscriptionMask::SOURCE
        | protocol::SubscriptionMask::SINK_INPUT
        | protocol::SubscriptionMask::SERVER;
    events.tell(Command::Subscribe(mask))?;
    let mut requests = Pulse::connect(client, Some(REPLY_TIMEOUT))?;
    loop {
        seen(requests.audio()?);
        protocol::read_command_message(&mut events.sock, events.version)
            .context("wait for a sound server event")?;
    }
}

pub fn watch(client: &CStr, mut seen: impl FnMut(Result<Audio, String>)) {
    let mut last = String::new();
    loop {
        if let Err(e) = follow(client, |audio| seen(Ok(audio))) {
            let why = format!("{e:#}");
            if why != last {
                log::warn!("audio: {why}");
                last = why.clone();
            }
            seen(Err(why));
        }
        std::thread::sleep(RETRY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn volume(percents: &[u32]) -> ChannelVolume {
        let mut v = ChannelVolume::empty();
        for p in percents {
            v.push(Volume::from_u32_clamped(Volume::NORM.as_u32() * p / 100));
        }
        v
    }

    #[test]
    fn setting_a_level_keeps_the_balance() {
        let half = at_percent(&volume(&[80, 40]), 40);
        assert_eq!(half, volume(&[40, 20]));
        assert_eq!(percent_of(&at_percent(&volume(&[0, 0]), 30)), 30);
        assert_eq!(percent_of(&ChannelVolume::empty()), 0);
    }

    #[test]
    fn a_missing_or_wrong_sized_cookie_is_sent_at_the_protocol_length() {
        assert_eq!(cookie(None), [0; COOKIE_BYTES]);
        assert_eq!(cookie(Some(Vec::new())), [0; COOKIE_BYTES]);
        assert_eq!(cookie(Some(vec![7; 300])), [7; COOKIE_BYTES]);
        assert_eq!(cookie(Some(vec![9; COOKIE_BYTES])), [9; COOKIE_BYTES]);
    }

    #[test]
    fn targets_parse() {
        assert_eq!("sink:a.b".parse(), Ok(Target::Sink("a.b".into())));
        assert_eq!("stream:4".parse(), Ok(Target::Stream(4)));
        for bad in ["", "speaker", "stream:x"] {
            assert!(bad.parse::<Target>().is_err(), "{bad}");
        }
    }
}
