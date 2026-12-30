//! PipeWire output. The stream is suspended while paused, so it costs no CPU.

use crate::noise::{Engine, Kind, RATE, Target};
use pipewire as pw;
use pw::{properties::properties, spa};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering::Relaxed};
use std::time::Duration;

/// Time allowed for the fade-out before the stream is suspended.
const FADE: Duration = Duration::from_millis(500);

/// Lock-free parameters read by the real-time thread.
struct Shared {
    playing: AtomicBool,
    kind: AtomicU8,
    volume: AtomicU32,
    balance: AtomicU32,
}

impl Shared {
    fn store(&self, t: Target) {
        self.playing.store(t.playing, Relaxed);
        self.kind.store(t.kind as u8, Relaxed);
        self.volume.store(t.volume.to_bits(), Relaxed);
        self.balance.store(t.balance.to_bits(), Relaxed);
    }

    fn load(&self) -> Target {
        Target {
            playing: self.playing.load(Relaxed),
            kind: Kind::ALL[self.kind.load(Relaxed) as usize],
            volume: f32::from_bits(self.volume.load(Relaxed)),
            balance: f32::from_bits(self.balance.load(Relaxed)),
        }
    }
}

pub struct Audio {
    shared: Arc<Shared>,
    wake: pw::channel::Sender<()>,
}

impl Audio {
    pub fn start(initial: Target) -> std::io::Result<Audio> {
        let shared = Arc::new(Shared {
            playing: AtomicBool::new(false),
            kind: AtomicU8::new(0),
            volume: AtomicU32::new(0),
            balance: AtomicU32::new(0),
        });
        shared.store(initial);
        let (wake, mut wake_rx) = pw::channel::channel();
        let thread_shared = shared.clone();
        std::thread::Builder::new().name("audio".into()).spawn(move || {
            pw::init();
            loop {
                // Returns when the PipeWire server goes away; then reconnect.
                let (rx, result) = run(&thread_shared, wake_rx);
                wake_rx = rx;
                if let Err(e) = result {
                    eprintln!("nojs: audio: {e}");
                }
                std::thread::sleep(Duration::from_secs(2));
            }
        })?;
        Ok(Audio { shared, wake })
    }

    pub fn set(&self, target: Target) {
        self.shared.store(target);
        let _ = self.wake.send(());
    }
}

type Wake = pw::channel::Receiver<()>;

fn run(shared: &Arc<Shared>, wake: Wake) -> (Wake, Result<(), pw::Error>) {
    let mainloop = match pw::main_loop::MainLoopRc::new(None) {
        Ok(m) => m,
        Err(e) => return (wake, Err(e)),
    };
    let stream = match open_stream(&mainloop, shared) {
        Ok(s) => s,
        Err(e) => return (wake, Err(e)),
    };

    let suspend = mainloop.loop_().add_timer({
        let (stream, shared) = (stream.stream.clone(), shared.clone());
        move |_| {
            if !shared.playing.load(Relaxed) {
                let _ = stream.set_active(false);
            }
        }
    });
    let suspend = std::rc::Rc::new(suspend);

    // `attach` needs a 'static callback but the timer borrows the loop, so the
    // callback only flags the change and the loop below acts on it.
    let changed = std::rc::Rc::new(std::cell::Cell::new(true));
    let attached = wake.attach(mainloop.loop_(), {
        let changed = changed.clone();
        move |()| changed.set(true)
    });

    let mut was_playing = false;
    while !stream.lost.get() {
        if changed.take() {
            let playing = shared.playing.load(Relaxed);
            if playing && !was_playing {
                let _ = stream.stream.set_active(true);
            } else if !playing && was_playing {
                suspend.update_timer(Some(FADE), None);
            }
            was_playing = playing;
        }
        mainloop.loop_().iterate(pw::loop_::Timeout::Infinite);
    }
    (attached.deattach(), Ok(()))
}

struct Stream {
    // Listeners must drop before the objects they listen to.
    _stream_listener: pw::stream::StreamListener<Engine>,
    _core_listener: pw::core::Listener,
    stream: pw::stream::StreamRc,
    lost: std::rc::Rc<std::cell::Cell<bool>>,
}

fn open_stream(
    mainloop: &pw::main_loop::MainLoopRc,
    shared: &Arc<Shared>,
) -> Result<Stream, pw::Error> {
    let context = pw::context::ContextRc::new(mainloop, None)?;
    let core = context.connect_rc(None)?;

    let lost = std::rc::Rc::new(std::cell::Cell::new(false));
    let core_listener = core
        .add_listener_local()
        .error({
            let lost = lost.clone();
            move |id, _seq, _res, message| {
                eprintln!("nojs: PipeWire: {message}");
                if id == pw::core::PW_ID_CORE {
                    lost.set(true);
                }
            }
        })
        .register();

    let stream = pw::stream::StreamRc::new(
        core,
        "nojs",
        properties! {
            *pw::keys::MEDIA_TYPE => "Audio",
            *pw::keys::MEDIA_CATEGORY => "Playback",
            *pw::keys::MEDIA_ROLE => "Music",
            *pw::keys::MEDIA_NAME => "Noise",
            *pw::keys::APP_NAME => "Nojs",
            *pw::keys::APP_ICON_NAME => "io.github.nefiron.Nojs",
            // Large buffers: fewer wake-ups, and latency does not matter here.
            *pw::keys::NODE_LATENCY => "4096/48000",
        },
    )?;

    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(1, |d| d.subsec_nanos());
    let rt = shared.clone();
    let stream_listener = stream
        .add_local_listener_with_user_data(Engine::new(seed))
        .process(move |stream, engine| {
            const STRIDE: usize = 8;
            let Some(mut buffer) = stream.dequeue_buffer() else { return };
            let wanted = buffer.requested() as usize * STRIDE;
            let Some(data) = buffer.datas_mut().first_mut() else { return };
            let mut size = 0;
            if let Some(slice) = data.data() {
                size = slice.len() / STRIDE * STRIDE;
                if wanted > 0 {
                    size = size.min(wanted);
                }
                engine.fill(&mut slice[..size], rt.load());
            }
            let chunk = data.chunk_mut();
            *chunk.offset_mut() = 0;
            *chunk.stride_mut() = STRIDE as _;
            *chunk.size_mut() = size as _;
        })
        .register()?;

    let mut info = spa::param::audio::AudioInfoRaw::new();
    info.set_format(spa::param::audio::AudioFormat::F32LE);
    info.set_rate(RATE);
    info.set_channels(2);
    let mut position = [0; spa::param::audio::MAX_CHANNELS];
    position[0] = spa::sys::SPA_AUDIO_CHANNEL_FL;
    position[1] = spa::sys::SPA_AUDIO_CHANNEL_FR;
    info.set_position(position);
    let format = spa::pod::serialize::PodSerializer::serialize(
        std::io::Cursor::new(Vec::new()),
        &spa::pod::Value::Object(spa::pod::Object {
            type_: spa::sys::SPA_TYPE_OBJECT_Format,
            id: spa::sys::SPA_PARAM_EnumFormat,
            properties: info.into(),
        }),
    )
    .expect("static audio format serializes")
    .0
    .into_inner();

    use pw::stream::StreamFlags as F;
    stream.connect(
        spa::utils::Direction::Output,
        None,
        F::AUTOCONNECT | F::MAP_BUFFERS | F::RT_PROCESS | F::INACTIVE,
        &mut [spa::pod::Pod::from_bytes(&format).expect("valid pod")],
    )?;

    Ok(Stream { _stream_listener: stream_listener, _core_listener: core_listener, stream, lost })
}
