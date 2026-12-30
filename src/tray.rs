use crate::noise::Kind;
use crate::state::{Command, State};
use ksni::menu::{MenuItem, RadioGroup, RadioItem, StandardItem};
use std::sync::mpsc::Sender;

pub struct Tray {
    pub state: State,
    pub tx: Sender<Command>,
    /// Whether the panel recolours single-colour icons to match itself.
    pub symbolic: bool,
}

/// GNOME, Cinnamon and KDE recolour symbolic icons. Panels elsewhere may draw
/// them as they are, dark on dark, so those get the full-colour icon.
pub fn panel_recolours_icons(desktop: &str) -> bool {
    desktop.split(':').any(|d| matches!(d, "GNOME" | "X-Cinnamon" | "Cinnamon" | "KDE"))
}

const SIDES: [(&str, f64); 5] = [
    ("Left only", -1.0),
    ("Mostly left", -0.5),
    ("Both sides", 0.0),
    ("Mostly right", 0.5),
    ("Right only", 1.0),
];

const VOLUME_STEP: f64 = 0.05;

impl Tray {
    fn send(&self, cmd: Command) {
        let _ = self.tx.send(cmd);
    }
}

fn item(
    label: impl Into<String>,
    enabled: bool,
    cmd: impl Fn(Option<String>) -> Command + Send + 'static,
) -> MenuItem<Tray> {
    StandardItem {
        label: label.into(),
        enabled,
        activate: Box::new(move |t: &mut Tray, token| t.send(cmd(token))),
        ..Default::default()
    }
    .into()
}

fn heading(label: impl Into<String>) -> MenuItem<Tray> {
    StandardItem { label: label.into(), enabled: false, ..Default::default() }.into()
}

fn radio(label: &str) -> RadioItem {
    RadioItem { label: label.into(), ..Default::default() }
}

impl ksni::Tray for Tray {
    fn id(&self) -> String {
        "nojs".into()
    }

    fn title(&self) -> String {
        "Nojs".into()
    }

    fn icon_name(&self) -> String {
        match (self.state.playing, self.symbolic) {
            (true, true) => "io.github.nefiron.Nojs-symbolic",
            (false, true) => "io.github.nefiron.Nojs-paused-symbolic",
            (true, false) => "io.github.nefiron.Nojs",
            (false, false) => "io.github.nefiron.Nojs-paused",
        }
        .into()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: if self.state.playing { "Noise playing" } else { "Noise paused" }.into(),
            ..Default::default()
        }
    }

    // Double-click opens the window, middle-click plays/pauses, scroll changes volume.
    fn activate(&mut self, _x: i32, _y: i32, token: Option<String>) {
        self.send(Command::ShowWindow(token));
    }

    fn secondary_activate(&mut self, _x: i32, _y: i32, _token: Option<String>) {
        self.send(Command::Toggle);
    }

    fn scroll(&mut self, delta: i32, orientation: ksni::Orientation, _token: Option<String>) {
        if matches!(orientation, ksni::Orientation::Vertical) && delta != 0 {
            self.send(Command::ChangeVolume(-0.02 * f64::from(delta.signum())));
        }
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let s = &self.state;
        // A balance between the presets selects none of them.
        let side = SIDES.iter().position(|(_, b)| (b - s.balance).abs() < 0.005);
        vec![
            item(if s.playing { "Pause" } else { "Play" }, true, |_| Command::Toggle),
            MenuItem::Separator,
            heading("Dominant side"),
            RadioGroup {
                selected: side.unwrap_or(usize::MAX),
                select: Box::new(|t: &mut Tray, i, _| t.send(Command::SetBalance(SIDES[i].1))),
                options: SIDES.iter().map(|(label, _)| radio(label)).collect(),
            }
            .into(),
            MenuItem::Separator,
            heading("Noise"),
            RadioGroup {
                selected: s.kind as usize,
                select: Box::new(|t: &mut Tray, i, _| t.send(Command::SetKind(Kind::ALL[i]))),
                options: Kind::ALL.iter().map(|k| radio(k.label())).collect(),
            }
            .into(),
            MenuItem::Separator,
            heading(format!("Volume {:.0}%", s.volume * 100.0)),
            item("Louder", s.volume < 1.0, |_| Command::ChangeVolume(VOLUME_STEP)),
            item("Quieter", s.volume > 0.0, |_| Command::ChangeVolume(-VOLUME_STEP)),
            MenuItem::Separator,
            item("Open Controls", true, Command::ShowWindow),
            item("Quit", true, |_| Command::Quit),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::panel_recolours_icons;

    #[test]
    fn unknown_panels_get_the_colour_icon() {
        for d in ["GNOME", "ubuntu:GNOME", "X-Cinnamon", "KDE"] {
            assert!(panel_recolours_icons(d), "{d}");
        }
        for d in ["", "XFCE", "MATE", "LXQt", "sway", "Hyprland"] {
            assert!(!panel_recolours_icons(d), "{d}");
        }
    }
}
