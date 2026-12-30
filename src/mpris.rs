//! The standard media player interface (MPRIS). It puts Nojs in GNOME's
//! notification panel and on the lock screen, next to other players.
//!
//! The noise usually runs in the background of something else, so media *keys*
//! are passed on to another player when there is one. Buttons in the panel
//! always control the noise.

use crate::side;
use crate::state::{Command, State};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use zbus::message::Header;
use zbus::{ObjectPath, Variant};
use zbus::{Connection, fdo, interface};

pub const PATH: &str = "/org/mpris/MediaPlayer2";
pub const NAME: &str = "org.mpris.MediaPlayer2.nojs";
const PREFIX: &str = "org.mpris.MediaPlayer2.";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
/// The services that turn key presses into player calls: GNOME's, Cinnamon's.
const MEDIA_KEYS: [&str; 2] =
    ["org.gnome.SettingsDaemon.MediaKeys", "org.cinnamon.SettingsDaemon.KeybindingHandler"];

pub struct Root {
    pub tx: Sender<Command>,
}

#[interface(name = "org.mpris.MediaPlayer2")]
impl Root {
    fn raise(&self) {
        let _ = self.tx.send(Command::ShowWindow(None));
    }
    fn quit(&self) {
        let _ = self.tx.send(Command::Quit);
    }
    #[zbus(property)]
    fn can_quit(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_raise(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn has_track_list(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn identity(&self) -> String {
        "Nojs".into()
    }
    #[zbus(property)]
    fn desktop_entry(&self) -> String {
        "io.github.nefiron.Nojs".into()
    }
    #[zbus(property)]
    fn supported_uri_schemes(&self) -> Vec<String> {
        vec![]
    }
    #[zbus(property)]
    fn supported_mime_types(&self) -> Vec<String> {
        vec![]
    }
}

pub struct Player {
    state: Arc<Mutex<State>>,
    tx: Sender<Command>,
    /// The player that last received a media key, so that a second press
    /// resumes what the first one paused.
    last: Mutex<Option<String>>,
}

impl Player {
    pub fn new(state: Arc<Mutex<State>>, tx: Sender<Command>) -> Self {
        Player { state, tx, last: Mutex::new(None) }
    }

    fn state(&self) -> State {
        *self.state.lock().unwrap()
    }

    async fn act(&self, method: &str, cmd: Command, bus: &Connection, header: &Header<'_>) {
        if !self.pass_on(method, bus, header).await.unwrap_or(false) {
            let _ = self.tx.send(cmd);
        }
    }

    /// Hand a media key press to another player. False if it is ours to handle.
    async fn pass_on(
        &self,
        method: &str,
        bus: &Connection,
        header: &Header<'_>,
    ) -> zbus::Result<bool> {
        let dbus = fdo::DBusProxy::new(bus).await?;
        let mut is_key = false;
        for service in MEDIA_KEYS {
            if let Ok(owner) = dbus.get_name_owner(service.try_into()?).await {
                is_key |= header.sender().is_some_and(|s| s.as_str() == owner.as_str());
            }
        }
        if !is_key {
            return Ok(false);
        }
        let mut others = Vec::new();
        for name in dbus.list_names().await? {
            let name = name.to_string();
            if name.starts_with(PREFIX)
                && name != NAME
                && let Ok(status) = playback_status(bus, &name).await
            {
                others.push((name, status));
            }
        }
        let last = self.last.lock().unwrap().clone();
        let Some(target) = choose(&others, last.as_deref()) else { return Ok(false) };
        bus.call_method(Some(target), PATH, Some(PLAYER), method, &()).await?;
        *self.last.lock().unwrap() = Some(target.to_owned());
        Ok(true)
    }
}

async fn playback_status(bus: &Connection, name: &str) -> zbus::Result<String> {
    let reply = bus
        .call_method(
            Some(name),
            PATH,
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &(PLAYER, "PlaybackStatus"),
        )
        .await?;
    let body = reply.body();
    let value: Variant = body.deserialize()?;
    Ok(String::try_from(value)?)
}

/// A playing player first, then the one used last, then any paused one.
fn choose<'a>(players: &'a [(String, String)], last: Option<&str>) -> Option<&'a str> {
    let find = |f: &dyn Fn(&(String, String)) -> bool| players.iter().find(|p| f(p));
    find(&|(_, status)| status == "Playing")
        .or_else(|| find(&|(name, status)| status == "Paused" && Some(name.as_str()) == last))
        .or_else(|| find(&|(_, status)| status == "Paused"))
        .map(|(name, _)| name.as_str())
}

/// The installed app icon, shown as the cover. Looks in the user's own data
/// folder first, then the system-wide ones.
fn cover() -> Option<String> {
    let home = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()).or_else(|| {
        Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share").into_os_string())
    });
    let system = std::env::var_os("XDG_DATA_DIRS")
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    home.map(PathBuf::from)
        .into_iter()
        .chain(std::env::split_paths(&system))
        .map(|dir| dir.join("icons/hicolor/scalable/apps/io.github.nefiron.Nojs.svg"))
        .find(|file| file.exists())
        .map(|file| format!("file://{}", file.display()))
}

#[interface(name = "org.mpris.MediaPlayer2.Player")]
impl Player {
    async fn play_pause(
        &self,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) {
        self.act("PlayPause", Command::Toggle, bus, &header).await;
    }
    async fn play(
        &self,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) {
        self.act("Play", Command::SetPlaying(true), bus, &header).await;
    }
    async fn pause(
        &self,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) {
        self.act("Pause", Command::SetPlaying(false), bus, &header).await;
    }
    async fn stop(
        &self,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) {
        self.act("Stop", Command::SetPlaying(false), bus, &header).await;
    }
    async fn next(
        &self,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) {
        self.act("Next", Command::NextKind, bus, &header).await;
    }
    async fn previous(
        &self,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) {
        self.act("Previous", Command::PreviousKind, bus, &header).await;
    }
    // Noise has no position or files; the interface still requires these.
    fn seek(&self, _offset: i64) {}
    fn set_position(&self, _track: ObjectPath<'_>, _position: i64) {}
    fn open_uri(&self, _uri: &str) -> fdo::Result<()> {
        Err(fdo::Error::NotSupported("Nojs does not open files".into()))
    }

    #[zbus(property)]
    fn playback_status(&self) -> String {
        if self.state().playing { "Playing" } else { "Paused" }.into()
    }
    #[zbus(property)]
    fn metadata(&self) -> HashMap<String, Variant<'static>> {
        let s = self.state();
        let track = ObjectPath::try_from(format!("/io/github/nefiron/Nojs/noise/{}", s.kind.id()))
            .expect("noise ids are valid path elements");
        let mut map = HashMap::from([
            ("mpris:trackid".to_owned(), Variant::from(track)),
            ("xesam:title".to_owned(), Variant::from(s.kind.title())),
            ("xesam:artist".to_owned(), Variant::from(vec![side::describe(s.balance)])),
        ]);
        if let Some(url) = cover() {
            map.insert("mpris:artUrl".to_owned(), Variant::from(url));
        }
        map
    }
    #[zbus(property)]
    fn volume(&self) -> f64 {
        self.state().volume
    }
    #[zbus(property)]
    fn set_volume(&self, volume: f64) {
        let _ = self.tx.send(Command::SetVolume(volume));
    }
    #[zbus(property(emits_changed_signal = "false"))]
    fn position(&self) -> i64 {
        0
    }
    #[zbus(property)]
    fn rate(&self) -> f64 {
        1.0
    }
    #[zbus(property)]
    fn minimum_rate(&self) -> f64 {
        1.0
    }
    #[zbus(property)]
    fn maximum_rate(&self) -> f64 {
        1.0
    }
    #[zbus(property)]
    fn can_go_next(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_go_previous(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_play(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_pause(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_seek(&self) -> bool {
        false
    }
    #[zbus(property(emits_changed_signal = "const"))]
    fn can_control(&self) -> bool {
        true
    }
}

/// Join or leave the desktop's media players.
pub async fn set_listed(bus: &Connection, listed: bool) {
    let result = if listed {
        bus.request_name(NAME).await
    } else {
        bus.release_name(NAME).await.map(|_| ())
    };
    if let Err(e) = result {
        eprintln!("nojs: media controls: {e}");
    }
}

/// Tell the desktop what changed between two states.
pub async fn announce(bus: &Connection, before: &State, now: &State) -> zbus::Result<()> {
    let player = bus.object_server().interface::<_, Player>(PATH).await?;
    let emitter = player.signal_emitter();
    let iface = player.get().await;
    if before.playing != now.playing {
        iface.playback_status_changed(emitter).await?;
    }
    if before.kind != now.kind || before.balance != now.balance {
        iface.metadata_changed(emitter).await?;
    }
    if before.volume != now.volume {
        iface.volume_changed(emitter).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::choose;

    #[test]
    fn media_keys_prefer_playing_then_last_used() {
        let p = |n: &str, s: &str| (n.to_owned(), s.to_owned());
        let all = [p("a", "Stopped"), p("b", "Paused"), p("c", "Paused"), p("d", "Playing")];
        assert_eq!(choose(&all, Some("c")), Some("d"));
        assert_eq!(choose(&all[..3], Some("c")), Some("c"));
        assert_eq!(choose(&all[..3], None), Some("b"));
        assert_eq!(choose(&all[..1], Some("a")), None);
    }
}
