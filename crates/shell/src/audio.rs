use std::ffi::{CStr, CString};
use std::io::BufReader;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::Mutex;
use std::sync::mpsc::{Sender, channel};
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

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Profile {
    pub name: String,
    pub description: String,
    pub available: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Card {
    pub name: String,
    pub description: String,
    pub profiles: Vec<Profile>,
    pub active: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Audio {
    pub server: String,
    pub sinks: Vec<Device>,
    pub sources: Vec<Device>,
    pub streams: Vec<Stream>,
    pub cards: Vec<Card>,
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
    fn connect(server: &Server, timeout: Option<Duration>) -> Result<Pulse> {
        let path = match &server.socket {
            Some(path) => path.clone(),
            None => pulseaudio::socket_path_from_env().context("no PulseAudio socket")?,
        };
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
        props.set(protocol::Prop::ApplicationName, server.client);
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

    fn cards(&mut self) -> Result<Vec<Card>> {
        let cards: Vec<protocol::CardInfo> = self.ask(Command::GetCardInfoList)?;
        Ok(cards.iter().map(card).collect())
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
            cards: self.cards()?,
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
                    name: prop(&s.props, protocol::Prop::ApplicationName)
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

fn prop(props: &protocol::Props, key: protocol::Prop) -> Option<String> {
    props.get(key).map(|b| {
        String::from_utf8_lossy(b)
            .trim_end_matches('\0')
            .to_string()
    })
}

fn card(info: &protocol::CardInfo) -> Card {
    Card {
        name: text(&info.name),
        description: prop(&info.props, protocol::Prop::DeviceDescription)
            .unwrap_or_else(|| text(&info.name)),
        profiles: info
            .profiles
            .iter()
            .map(|p| Profile {
                name: text(&p.name),
                description: text(p.description.as_deref().unwrap_or(&p.name)),
                available: p.available != 0,
            })
            .collect(),
        active: info.active_profile.as_deref().map(text).unwrap_or_default(),
    }
}

pub trait Backend: Send + Sync {
    fn read(&self) -> Result<Audio>;
    fn set_volume(&self, target: &Target, percent: u32) -> Result<()>;
    fn toggle_mute(&self, target: &Target) -> Result<()>;
    fn set_default(&self, target: &Target) -> Result<()>;
    fn set_profile(&self, card: &str, profile: &str) -> Result<()>;
    fn watch(&self, seen: &mut dyn FnMut(Result<Audio, String>));
}

#[derive(Clone, Debug)]
pub struct Server {
    client: &'static CStr,
    socket: Option<PathBuf>,
}

impl Server {
    pub fn new(client: &'static CStr) -> Server {
        Server {
            client,
            socket: None,
        }
    }

    pub fn at(client: &'static CStr, socket: PathBuf) -> Server {
        Server {
            client,
            socket: Some(socket),
        }
    }

    fn open(&self) -> Result<Pulse> {
        Pulse::connect(self, Some(REPLY_TIMEOUT))
    }

    fn follow(&self, seen: &mut dyn FnMut(Result<Audio, String>)) -> Result<()> {
        let mut events = Pulse::connect(self, None)?;
        let mask = protocol::SubscriptionMask::SINK
            | protocol::SubscriptionMask::SOURCE
            | protocol::SubscriptionMask::SINK_INPUT
            | protocol::SubscriptionMask::CARD
            | protocol::SubscriptionMask::SERVER;
        events.tell(Command::Subscribe(mask))?;
        let mut requests = self.open()?;
        loop {
            seen(Ok(requests.audio()?));
            protocol::read_command_message(&mut events.sock, events.version)
                .context("wait for a sound server event")?;
        }
    }
}

impl Backend for Server {
    fn read(&self) -> Result<Audio> {
        self.open()?.audio()
    }

    fn set_volume(&self, target: &Target, percent: u32) -> Result<()> {
        let mut pulse = self.open()?;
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

    fn toggle_mute(&self, target: &Target) -> Result<()> {
        let mut pulse = self.open()?;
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

    fn set_default(&self, target: &Target) -> Result<()> {
        let command = match target {
            Target::Sink(n) => Command::SetDefaultSink(name(n)?),
            Target::Source(n) => Command::SetDefaultSource(name(n)?),
            Target::Stream(_) => bail!("a stream cannot be the default device"),
        };
        self.open()?.tell(command)
    }

    fn set_profile(&self, card: &str, profile: &str) -> Result<()> {
        let command = Command::SetCardProfile(protocol::SetCardProfileParams {
            card_index: None,
            card_name: Some(name(card)?),
            profile_name: name(profile)?,
        });
        self.open()?.tell(command)
    }

    fn watch(&self, seen: &mut dyn FnMut(Result<Audio, String>)) {
        let mut last = String::new();
        loop {
            if let Err(e) = self.follow(seen) {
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
}

#[derive(Default)]
pub struct Fake {
    state: Mutex<(Audio, Vec<Sender<Audio>>)>,
}

impl Fake {
    pub fn new(audio: Audio) -> Fake {
        Fake {
            state: Mutex::new((audio, Vec::new())),
        }
    }

    fn change(&self, apply: impl FnOnce(&mut Audio) -> Result<()>) -> Result<()> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let (audio, watchers) = &mut *state;
        apply(audio)?;
        watchers.retain(|w| w.send(audio.clone()).is_ok());
        Ok(())
    }
}

fn level_mut<'a>(audio: &'a mut Audio, target: &Target) -> Result<(&'a mut u32, &'a mut bool)> {
    let found = match target {
        Target::Sink(n) => audio
            .sinks
            .iter_mut()
            .find(|d| d.name == *n)
            .map(|d| (&mut d.percent, &mut d.muted)),
        Target::Source(n) => audio
            .sources
            .iter_mut()
            .find(|d| d.name == *n)
            .map(|d| (&mut d.percent, &mut d.muted)),
        Target::Stream(index) => audio
            .streams
            .iter_mut()
            .find(|s| s.index == *index)
            .map(|s| (&mut s.percent, &mut s.muted)),
    };
    found.ok_or_else(|| anyhow!("no audio target {target:?}"))
}

impl Backend for Fake {
    fn read(&self) -> Result<Audio> {
        Ok(self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .0
            .clone())
    }

    fn set_volume(&self, target: &Target, percent: u32) -> Result<()> {
        self.change(|a| level_mut(a, target).map(|(level, _)| *level = percent))
    }

    fn toggle_mute(&self, target: &Target) -> Result<()> {
        self.change(|a| level_mut(a, target).map(|(_, muted)| *muted = !*muted))
    }

    fn set_default(&self, target: &Target) -> Result<()> {
        self.change(|a| {
            level_mut(a, target)?;
            match target {
                Target::Sink(n) => a.default_sink = n.clone(),
                Target::Source(n) => a.default_source = n.clone(),
                Target::Stream(_) => bail!("a stream cannot be the default device"),
            }
            Ok(())
        })
    }

    fn set_profile(&self, card: &str, profile: &str) -> Result<()> {
        self.change(|a| {
            let found = a
                .cards
                .iter_mut()
                .find(|c| c.name == card && c.profiles.iter().any(|p| p.name == profile))
                .ok_or_else(|| anyhow!("no profile {profile:?} on card {card:?}"))?;
            found.active = profile.into();
            Ok(())
        })
    }

    fn watch(&self, seen: &mut dyn FnMut(Result<Audio, String>)) {
        let (send, receive) = channel();
        let now = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.1.push(send);
            state.0.clone()
        };
        seen(Ok(now));
        for audio in receive {
            seen(Ok(audio));
        }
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
    fn watchers_of_a_backend_hear_every_change() {
        let fake = std::sync::Arc::new(Fake::new(Audio {
            sinks: vec![Device {
                name: "a".into(),
                description: "A".into(),
                percent: 10,
                muted: false,
            }],
            ..Audio::default()
        }));
        let (send, heard) = channel();
        let watched = fake.clone();
        std::thread::spawn(move || {
            watched.watch(&mut |audio| {
                let _ = send.send(audio);
            });
        });
        let next = || {
            heard
                .recv_timeout(Duration::from_secs(5))
                .expect("a reading")
                .expect("no failure")
        };
        assert_eq!(next().sinks[0].percent, 10);
        fake.set_volume(&Target::Sink("a".into()), 30).unwrap();
        assert_eq!(next().sinks[0].percent, 30);
        assert!(fake.toggle_mute(&Target::Stream(9)).is_err());
        assert!(fake.set_profile("none", "off").is_err());
    }

    fn answer(sock: std::os::unix::net::UnixListener, asked: Sender<Command>) {
        let version = protocol::MAX_VERSION;
        for stream in sock.incoming() {
            let mut stream = BufReader::new(stream.unwrap());
            while let Ok((seq, command)) = protocol::read_command_message(&mut stream, version) {
                let out = stream.get_mut();
                match &command {
                    Command::Auth(_) => protocol::write_reply_message(
                        out,
                        seq,
                        &protocol::AuthReply {
                            version,
                            use_memfd: false,
                            use_shm: false,
                        },
                        version,
                    ),
                    Command::SetClientName(_) => protocol::write_reply_message(
                        out,
                        seq,
                        &protocol::SetClientNameReply { client_id: 1 },
                        version,
                    ),
                    Command::GetServerInfo => protocol::write_reply_message(
                        out,
                        seq,
                        &protocol::ServerInfo::default(),
                        version,
                    ),
                    Command::GetCardInfoList => {
                        protocol::write_reply_message(out, seq, &vec![headphones()], version)
                    }
                    Command::GetSinkInfoList => protocol::write_reply_message(
                        out,
                        seq,
                        &Vec::<protocol::SinkInfo>::new(),
                        version,
                    ),
                    Command::GetSourceInfoList => protocol::write_reply_message(
                        out,
                        seq,
                        &Vec::<protocol::SourceInfo>::new(),
                        version,
                    ),
                    Command::GetSinkInputInfoList => protocol::write_reply_message(
                        out,
                        seq,
                        &Vec::<protocol::SinkInputInfo>::new(),
                        version,
                    ),
                    _ => {
                        asked.send(command.clone()).unwrap();
                        protocol::write_ack_message(out, seq)
                    }
                }
                .unwrap();
            }
        }
    }

    fn headphones() -> protocol::CardInfo {
        let mut props = protocol::Props::new();
        props.set(protocol::Prop::DeviceDescription, c"Headphones");
        let profile = |name: &CStr, available| protocol::CardProfileInfo {
            name: name.into(),
            description: None,
            priority: 0,
            available,
            num_sinks: 1,
            num_sources: 0,
        };
        protocol::CardInfo {
            index: 0,
            name: c"bluez_card.1".into(),
            props,
            owner_module_index: None,
            driver: None,
            ports: Vec::new(),
            profiles: vec![profile(c"a2dp-sink", 1), profile(c"headset-head-unit", 0)],
            active_profile: Some(c"a2dp-sink".into()),
        }
    }

    #[test]
    fn cards_are_read_and_switched_over_the_protocol() {
        let dir = std::env::temp_dir().join(format!("glass-audio-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("native");
        let _ = std::fs::remove_file(&path);
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let (send, asked) = channel();
        std::thread::spawn(move || answer(listener, send));
        let server = Server::at(c"test", path);
        let card = server.read().unwrap().cards.remove(0);
        assert_eq!(card.description, "Headphones");
        assert_eq!(card.active, "a2dp-sink");
        let seen: Vec<_> = card
            .profiles
            .iter()
            .map(|p| (p.name.as_str(), p.available))
            .collect();
        assert_eq!(seen, [("a2dp-sink", true), ("headset-head-unit", false)]);
        server.set_profile(&card.name, "headset-head-unit").unwrap();
        let told = asked.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(
            matches!(&told, Command::SetCardProfile(p) if p.profile_name.as_c_str() == c"headset-head-unit"),
            "{told:?}"
        );
        std::fs::remove_dir_all(dir).unwrap();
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
