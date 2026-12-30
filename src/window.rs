//! `nojs-window`: the controls. Talks to the player over D-Bus and holds no
//! state of its own, so it can be closed at any time while the noise plays on.

mod side;

use adw::prelude::*;
use adw::{gio, glib, gtk};
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

const APP_ID: &str = "io.github.nefiron.Nojs";
const BUS: &str = "io.github.nefiron.Nojs.Player";
const PATH: &str = "/io/github/nefiron/Nojs/Player";

const NOISES: [(&str, &str); 4] =
    [("white", "White"), ("pink", "Pink"), ("brown", "Brown"), ("high", "High hiss")];

type Wire = (bool, String, f64, f64, bool);

fn main() -> glib::ExitCode {
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_activate(|app| match app.active_window() {
        Some(window) => window.present(),
        None => match connect() {
            Ok(player) => build(app, player),
            Err(e) => {
                eprintln!("nojs-window: the player is not running ({e}); start it with `nojs`");
                app.quit();
            }
        },
    });
    app.run()
}

fn connect() -> Result<gio::DBusProxy, glib::Error> {
    let proxy = gio::DBusProxy::for_bus_sync(
        gio::BusType::Session,
        gio::DBusProxyFlags::DO_NOT_LOAD_PROPERTIES,
        None,
        BUS,
        PATH,
        BUS,
        gio::Cancellable::NONE,
    )?;
    read_state(&proxy)?;
    Ok(proxy)
}

fn read_state(player: &gio::DBusProxy) -> Result<Wire, glib::Error> {
    let reply =
        player.call_sync("State", None, gio::DBusCallFlags::NONE, 3000, gio::Cancellable::NONE)?;
    reply
        .get::<Wire>()
        .ok_or_else(|| glib::Error::new(gio::IOErrorEnum::InvalidData, "unexpected reply"))
}

fn send(player: &gio::DBusProxy, method: &str, args: glib::Variant) {
    let method_name = method.to_owned();
    player.call(
        method,
        Some(&args),
        gio::DBusCallFlags::NONE,
        3000,
        gio::Cancellable::NONE,
        move |result| {
            if let Err(e) = result {
                eprintln!("nojs-window: {method_name}: {e}");
            }
        },
    );
}

fn slider(min: f64, max: f64, step: f64, label: &str) -> gtk::Scale {
    let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, min, max, step);
    scale.set_hexpand(true);
    scale.set_draw_value(false);
    scale.update_property(&[gtk::accessible::Property::Label(label)]);
    scale
}

/// A titled block with an optional live value on the right.
fn section(title: &str, value: Option<&gtk::Label>, control: &impl IsA<gtk::Widget>) -> gtk::Box {
    let header = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    let title = gtk::Label::builder().label(title).xalign(0.0).hexpand(true).build();
    title.add_css_class("heading");
    header.append(&title);
    if let Some(value) = value {
        value.add_css_class("dim-label");
        value.add_css_class("numeric");
        header.append(value);
    }
    let block = gtk::Box::new(gtk::Orientation::Vertical, 6);
    block.append(&header);
    block.append(control);
    block
}

fn build(app: &adw::Application, player: gio::DBusProxy) {
    let play_content = adw::ButtonContent::new();
    let play = gtk::Button::builder().child(&play_content).halign(gtk::Align::Center).build();
    play.add_css_class("pill");
    play.add_css_class("suggested-action");

    let side_value = gtk::Label::new(Some(&side::describe(0.0)));
    let side = slider(-1.0, 1.0, 0.05, "Dominant side");
    side.set_has_origin(false);
    side.add_mark(-1.0, gtk::PositionType::Bottom, Some("Left"));
    side.add_mark(0.0, gtk::PositionType::Bottom, Some("Both"));
    side.add_mark(1.0, gtk::PositionType::Bottom, Some("Right"));

    let volume_value = gtk::Label::new(Some("0%"));
    let volume = slider(0.0, 1.0, 0.02, "Volume");

    let noise = adw::ToggleGroup::new();
    noise.set_homogeneous(true);
    for (id, label) in NOISES {
        noise.add(adw::Toggle::builder().name(id).label(label).build());
    }

    let login = adw::SwitchRow::builder()
        .title("Start at login")
        .subtitle("Sits in the tray, paused, until you press play")
        .active(autostart_file().exists())
        .build();
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).build();
    list.add_css_class("boxed-list");
    list.append(&login);
    let media = adw::SwitchRow::builder()
        .title("Show in media controls")
        .subtitle("Turn off if media keys pause the noise instead of your music")
        .build();
    list.append(&media);

    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(24)
        .margin_top(12)
        .margin_bottom(24)
        .margin_start(24)
        .margin_end(24)
        .build();
    content.append(&play);
    content.append(&section("Dominant side", Some(&side_value), &side));
    content.append(&section("Volume", Some(&volume_value), &volume));
    content.append(&section("Noise", None, &noise));
    content.append(&list);

    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(&content));

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("Nojs")
        .default_width(420)
        .resizable(false)
        .content(&view)
        .build();

    // Set while widgets are being updated from the player, so that does not
    // get sent straight back.
    let syncing = Rc::new(Cell::new(false));
    // While a slider is being moved, the player's echoes lag behind the
    // pointer; ignoring them keeps the slider from jumping back.
    let touched = Rc::new(Cell::new(None::<Instant>));

    let show = {
        let (side, volume, noise) = (side.clone(), volume.clone(), noise.clone());
        let media = media.clone();
        let (syncing, touched) = (syncing.clone(), touched.clone());
        move |(playing, kind, vol, bal, listed): Wire| {
            syncing.set(true);
            media.set_active(listed);
            play_content.set_label(if playing { "Pause" } else { "Play" });
            play_content.set_icon_name(if playing {
                "media-playback-pause-symbolic"
            } else {
                "media-playback-start-symbolic"
            });
            if noise.active_name().as_deref() != Some(kind.as_str()) {
                noise.set_active_name(Some(&kind));
            }
            if touched.get().is_none_or(|t| t.elapsed() > Duration::from_millis(400)) {
                side.set_value(bal);
                volume.set_value(vol);
            }
            syncing.set(false);
        }
    };

    side.connect_value_changed({
        let (player, syncing, touched) = (player.clone(), syncing.clone(), touched.clone());
        move |s| {
            side_value.set_label(&side::describe(s.value()));
            if !syncing.get() {
                touched.set(Some(Instant::now()));
                send(&player, "SetBalance", (s.value(),).to_variant());
            }
        }
    });
    volume.connect_value_changed({
        let (player, syncing, touched) = (player.clone(), syncing.clone(), touched.clone());
        move |s| {
            volume_value.set_label(&format!("{:.0}%", s.value() * 100.0));
            if !syncing.get() {
                touched.set(Some(Instant::now()));
                send(&player, "SetVolume", (s.value(),).to_variant());
            }
        }
    });
    // Snap to the middle: "equal on both sides" should be easy to hit.
    side.connect_change_value(|s, _, value| {
        if value.abs() < 0.04 {
            s.set_value(0.0);
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    noise.connect_active_name_notify({
        let (player, syncing) = (player.clone(), syncing.clone());
        move |n| {
            if let (false, Some(name)) = (syncing.get(), n.active_name()) {
                send(&player, "SetNoise", (name.as_str(),).to_variant());
            }
        }
    });
    play.connect_clicked({
        let player = player.clone();
        move |_| send(&player, "Toggle", ().to_variant())
    });
    media.connect_active_notify({
        let (player, syncing) = (player.clone(), syncing.clone());
        move |row| {
            if !syncing.get() {
                send(&player, "SetMedia", (row.is_active(),).to_variant());
            }
        }
    });
    login.connect_active_notify(|row| {
        if let Err(e) = set_autostart(row.is_active()) {
            eprintln!("nojs-window: start at login: {e}");
        }
    });

    // Subscribe before reading, so no change can fall in between.
    player.connect_local("g-signal", false, {
        let show = show.clone();
        move |args| {
            let name = args[2].get::<String>().ok()?;
            let body = args[3].get::<glib::Variant>().ok()?;
            if name == "Changed"
                && let Some(state) = body.get::<Wire>()
            {
                show(state);
            }
            None
        }
    });
    match read_state(&player) {
        Ok(state) => show(state),
        Err(_) => return app.quit(),
    }
    // Quitting from the tray closes the controls as well.
    player.connect_notify_local(Some("g-name-owner"), {
        let app = app.clone();
        move |p, _| {
            if p.name_owner().is_none() {
                app.quit();
            }
        }
    });

    window.present();
}

fn autostart_file() -> PathBuf {
    glib::user_config_dir().join("autostart").join(format!("{APP_ID}.desktop"))
}

fn set_autostart(enabled: bool) -> std::io::Result<()> {
    let file = autostart_file();
    if !enabled {
        return match std::fs::remove_file(file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    let program = std::env::current_exe()?.with_file_name("nojs");
    std::fs::create_dir_all(file.parent().unwrap())?;
    std::fs::write(
        file,
        format!(
            "[Desktop Entry]\nType=Application\nName=Nojs\nComment=Noise for tinnitus relief\n\
             Exec=\"{}\" daemon\nIcon={APP_ID}\nNoDisplay=true\n",
            program.display()
        ),
    )
}
