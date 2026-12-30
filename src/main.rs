//! `nojs`: the background player (audio, tray icon, D-Bus service) and its
//! command line. The window is a separate program, `nojs-window`, so the
//! toolkit is only in memory while the window is open.

mod audio;
mod mpris;
mod noise;
mod side;
mod state;
mod tray;

use ksni::blocking::TrayMethods;
use noise::Kind;
use state::{Command, State};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{ExitCode, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use zbus::{Connection, block_on, connection, fdo};

const BUS: &str = "io.github.nefiron.Nojs.Player";
const PATH: &str = "/io/github/nefiron/Nojs/Player";

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const USAGE: &str = "\
Usage: nojs [COMMAND]

With no command, opens the controls (starting the tray player if needed).

  toggle | play | pause     control playback
  side <-100..100>          -100 = left only, 0 = both, 100 = right only
  volume <0..100>
  noise <white|pink|brown|high>
  media <on|off>            appear among the desktop's media players
  status
  daemon                    run only the tray player
  quit                      stop the tray player";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args[..] {
        ["daemon"] => daemon(),
        ["-h" | "--help" | "help"] => {
            println!("{USAGE}");
            Ok(())
        }
        _ => block_on(client(&args)),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("nojs: {e}");
            ExitCode::FAILURE
        }
    }
}

// ---- Background player -------------------------------------------------

struct Service {
    state: Arc<Mutex<State>>,
    tx: Sender<Command>,
}

impl Service {
    fn send(&self, cmd: Command) {
        let _ = self.tx.send(cmd);
    }
}

type Wire = (bool, String, f64, f64, bool);

fn wire(s: &State) -> Wire {
    (s.playing, s.kind.id().into(), s.volume, s.balance, s.media)
}

#[zbus::interface(name = "io.github.nefiron.Nojs.Player")]
impl Service {
    fn state(&self) -> Wire {
        wire(&self.state.lock().unwrap())
    }
    fn set_playing(&self, playing: bool) {
        self.send(Command::SetPlaying(playing));
    }
    fn toggle(&self) {
        self.send(Command::Toggle);
    }
    fn set_noise(&self, noise: &str) -> fdo::Result<()> {
        let kind = Kind::from_id(noise)
            .ok_or_else(|| fdo::Error::InvalidArgs(format!("unknown noise '{noise}'")))?;
        self.send(Command::SetKind(kind));
        Ok(())
    }
    fn set_volume(&self, volume: f64) {
        self.send(Command::SetVolume(volume));
    }
    fn set_balance(&self, balance: f64) {
        self.send(Command::SetBalance(balance));
    }
    fn set_media(&self, listed: bool) {
        self.send(Command::SetMedia(listed));
    }
    fn quit(&self) {
        self.send(Command::Quit);
    }
}

fn daemon() -> Result<()> {
    let mut state = State::load();
    let shared = Arc::new(Mutex::new(state));
    let (tx, rx) = mpsc::channel();

    let service = Service { state: shared.clone(), tx: tx.clone() };
    // In order, so the last step of a slider drag is the one that sticks.
    let bus = block_on(
        connection::Builder::session()
            .serve_at(PATH, service)
            .serve_at(mpris::PATH, mpris::Root { tx: tx.clone() })
            .serve_at(mpris::PATH, mpris::Player::new(shared.clone(), tx.clone()))
            // Another player that hangs must not hang us when passing on a key.
            .method_timeout(Duration::from_secs(1))
            .serve_calls_sequentially(true)
            .build(),
    )?;
    use fdo::{RequestNameFlags, RequestNameReply};
    match block_on(bus.request_name_with_flags(BUS, RequestNameFlags::DO_NOT_QUEUE)) {
        Ok(RequestNameReply::PrimaryOwner) => {}
        Ok(_) | Err(zbus::Error::NameTaken) => return Ok(()), // already running
        Err(e) => return Err(e.into()),
    }

    if state.media {
        block_on(mpris::set_listed(&bus, true));
    }

    let audio = audio::Audio::start(state.target())?;
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let symbolic = tray::panel_recolours_icons(&desktop);
    // At login the panel may appear after us; wait for it rather than fail.
    let tray = tray::Tray { state, tx, symbolic }
        .assume_sni_available(true)
        .spawn()
        .inspect_err(|e| eprintln!("nojs: no tray icon: {e}"))
        .ok();

    // Settings are written once changes settle, not on every slider step.
    const SETTLE: Duration = Duration::from_millis(700);
    let mut unsaved = false;
    loop {
        let cmd = if unsaved {
            match rx.recv_timeout(SETTLE) {
                Err(RecvTimeoutError::Timeout) => {
                    state.save();
                    unsaved = false;
                    continue;
                }
                other => other.ok(),
            }
        } else {
            rx.recv().ok()
        };
        let before = state;
        match cmd {
            None | Some(Command::Quit) => break,
            Some(Command::ShowWindow(token)) => {
                if let Err(e) = spawn_window(token) {
                    eprintln!("nojs: cannot open the controls: {e}");
                }
            }
            Some(cmd) => state.apply(&cmd),
        }
        if state != before {
            unsaved = true;
            *shared.lock().unwrap() = state;
            audio.set(state.target());
            if let Some(tray) = &tray {
                tray.update(|t| t.state = state);
            }
            let _ = block_on(bus.emit_signal(None::<&str>, PATH, BUS, "Changed", &wire(&state)));
            if state.media != before.media {
                block_on(mpris::set_listed(&bus, state.media));
            }
            let _ = block_on(mpris::announce(&bus, &before, &state));
        }
    }

    if unsaved {
        state.save();
    }
    // Step aside first: a start during the fade-out must get a new player,
    // not talk to this one.
    let _ = block_on(bus.release_name(mpris::NAME));
    let _ = block_on(bus.release_name(BUS));
    if state.playing {
        // Fade out instead of cutting off.
        state.playing = false;
        audio.set(state.target());
        std::thread::sleep(Duration::from_millis(300));
    }
    Ok(())
}

fn window_program() -> PathBuf {
    std::env::current_exe()
        .map(|p| p.with_file_name("nojs-window"))
        .ok()
        .filter(|p| p.exists())
        .unwrap_or_else(|| "nojs-window".into())
}

fn spawn_window(token: Option<String>) -> std::io::Result<()> {
    let mut cmd = std::process::Command::new(window_program());
    if let Some(token) = token {
        cmd.env("XDG_ACTIVATION_TOKEN", token);
    }
    let mut child = cmd.stdin(Stdio::null()).spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

// ---- Command line ------------------------------------------------------

async fn is_running(bus: &Connection) -> Result<bool> {
    Ok(fdo::DBusProxy::new(bus).await?.name_has_owner(BUS.try_into()?).await?)
}

async fn ensure_running(bus: &Connection) -> Result<()> {
    if is_running(bus).await? {
        return Ok(());
    }
    std::process::Command::new(std::env::current_exe()?)
        .arg("daemon")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .env_remove("XDG_ACTIVATION_TOKEN")
        .env_remove("DESKTOP_STARTUP_ID")
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while !is_running(bus).await? {
        if Instant::now() > deadline {
            return Err("the player did not start; try `nojs daemon` to see why".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

fn percent(text: &str, min: f64) -> Result<f64> {
    match text.trim_end_matches('%').parse::<f64>() {
        Ok(n) if (min..=100.0).contains(&n) => Ok(n / 100.0),
        _ => Err(format!("'{text}' is not a number from {min} to 100").into()),
    }
}

async fn client(args: &[&str]) -> Result<()> {
    let bus = Connection::session().await?;
    let send = |method: &'static str| bus.call_method(Some(BUS), PATH, Some(BUS), method, &());

    match *args {
        [] => {
            ensure_running(&bus).await?;
            return Err(std::process::Command::new(window_program()).exec().into());
        }
        ["quit"] => {
            if is_running(&bus).await? {
                send("Quit").await?;
                let deadline = Instant::now() + Duration::from_secs(3);
                while is_running(&bus).await? && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        }
        ["status"] => {
            if !is_running(&bus).await? {
                println!("not running");
                return Ok(());
            }
            let reply = send("State").await?;
            let (playing, noise, volume, balance, media): Wire = reply.body().deserialize()?;
            println!(
                "{} noise={noise} volume={:.0} side={:.0} media={}",
                if playing { "playing" } else { "paused" },
                volume * 100.0,
                balance * 100.0,
                if media { "on" } else { "off" }
            );
        }
        ["toggle"] => {
            ensure_running(&bus).await?;
            send("Toggle").await?;
        }
        ["play" | "pause"] => {
            ensure_running(&bus).await?;
            bus.call_method(Some(BUS), PATH, Some(BUS), "SetPlaying", &(args[0] == "play")).await?;
        }
        ["side", value] => {
            let value = percent(value, -100.0)?;
            ensure_running(&bus).await?;
            bus.call_method(Some(BUS), PATH, Some(BUS), "SetBalance", &value).await?;
        }
        ["volume", value] => {
            let value = percent(value, 0.0)?;
            ensure_running(&bus).await?;
            bus.call_method(Some(BUS), PATH, Some(BUS), "SetVolume", &value).await?;
        }
        ["media", value @ ("on" | "off")] => {
            ensure_running(&bus).await?;
            bus.call_method(Some(BUS), PATH, Some(BUS), "SetMedia", &(value == "on")).await?;
        }
        ["noise", value] => {
            ensure_running(&bus).await?;
            bus.call_method(Some(BUS), PATH, Some(BUS), "SetNoise", &value).await?;
        }
        _ => return Err(format!("unknown command\n\n{USAGE}").into()),
    }
    Ok(())
}
