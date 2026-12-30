//! User-visible settings and where they are stored.

use crate::noise::{Kind, Target};
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct State {
    pub playing: bool,
    pub kind: Kind,
    pub volume: f64,
    pub balance: f64,
    /// Listed among the desktop's media players.
    pub media: bool,
}

impl Default for State {
    fn default() -> Self {
        State { playing: false, kind: Kind::Pink, volume: 0.4, balance: 0.0, media: true }
    }
}

#[derive(Debug)]
pub enum Command {
    SetPlaying(bool),
    Toggle,
    SetKind(Kind),
    NextKind,
    PreviousKind,
    SetVolume(f64),
    ChangeVolume(f64),
    SetBalance(f64),
    SetMedia(bool),
    ShowWindow(Option<String>),
    Quit,
}

impl State {
    /// Apply a settings command; the others leave the state unchanged.
    pub fn apply(&mut self, cmd: &Command) {
        match *cmd {
            Command::SetPlaying(p) => self.playing = p,
            Command::SetMedia(m) => self.media = m,
            Command::Toggle => self.playing = !self.playing,
            Command::SetKind(k) => self.kind = k,
            Command::NextKind => self.kind = self.kind.step(1),
            Command::PreviousKind => self.kind = self.kind.step(-1),
            Command::SetVolume(v) if v.is_finite() => self.volume = v.clamp(0.0, 1.0),
            Command::ChangeVolume(d) if d.is_finite() => {
                self.volume = (self.volume + d).clamp(0.0, 1.0)
            }
            Command::SetBalance(b) if b.is_finite() => self.balance = b.clamp(-1.0, 1.0),
            _ => {}
        }
    }

    pub fn target(&self) -> Target {
        Target {
            playing: self.playing,
            kind: self.kind,
            volume: self.volume as f32,
            balance: self.balance as f32,
        }
    }

    /// Saved settings. Always starts paused, so logging in is never loud.
    pub fn load() -> State {
        config_file()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|text| State::parse(&text))
            .unwrap_or_default()
    }

    fn parse(text: &str) -> State {
        let mut state = State::default();
        for (key, value) in text.lines().filter_map(|l| l.split_once('=')) {
            let value = value.trim();
            let number = value.parse().unwrap_or(f64::NAN);
            match key.trim() {
                "noise" => state.kind = Kind::from_id(value).unwrap_or(state.kind),
                "volume" => state.apply(&Command::SetVolume(number)),
                "balance" => state.apply(&Command::SetBalance(number)),
                "media" => state.media = value != "off",
                _ => {}
            }
        }
        state
    }

    fn serialize(&self) -> String {
        format!(
            "noise={}\nvolume={:.3}\nbalance={:.3}\nmedia={}\n",
            self.kind.id(),
            self.volume,
            self.balance,
            if self.media { "on" } else { "off" }
        )
    }

    pub fn save(&self) {
        let Some(path) = config_file() else { return };
        let write = || {
            std::fs::create_dir_all(path.parent().unwrap())?;
            std::fs::write(&path, self.serialize())
        };
        if let Err(e) = write() {
            eprintln!("nojs: cannot save {}: {e}", path.display());
        }
    }
}

fn config_file() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".config")))?;
    Some(base.join("nojs/settings"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_but_start_paused() {
        let s = State { playing: true, kind: Kind::High, volume: 0.25, balance: -0.7, media: false };
        assert_eq!(State::parse(&s.serialize()), State { playing: false, ..s });
    }

    #[test]
    fn stepping_through_kinds_wraps() {
        let mut s = State { kind: Kind::White, ..State::default() };
        s.apply(&Command::PreviousKind);
        assert_eq!(s.kind, Kind::High);
        s.apply(&Command::NextKind);
        assert_eq!(s.kind, Kind::White);
    }

    #[test]
    fn bad_values_are_ignored_or_clamped() {
        assert_eq!(State::parse("volume=NaN\nnoise=x\njunk\nbalance=\n"), State::default());
        assert_eq!(State::parse("volume=9").volume, 1.0);
    }
}
