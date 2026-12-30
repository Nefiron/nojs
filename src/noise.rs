//! Noise synthesis. Everything here runs on the real-time audio thread:
//! no allocation, no locks, no I/O.

pub const RATE: u32 = 48_000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    White,
    Pink,
    Brown,
    High,
}

impl Kind {
    pub const ALL: [Kind; 4] = [Kind::White, Kind::Pink, Kind::Brown, Kind::High];

    pub fn id(self) -> &'static str {
        match self {
            Kind::White => "white",
            Kind::Pink => "pink",
            Kind::Brown => "brown",
            Kind::High => "high",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::White => "White",
            Kind::Pink => "Pink",
            Kind::Brown => "Brown",
            Kind::High => "High hiss",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Kind::White => "White noise",
            Kind::Pink => "Pink noise",
            Kind::Brown => "Brown noise",
            Kind::High => "High hiss",
        }
    }

    /// The kind `offset` places further on, wrapping around.
    pub fn step(self, offset: isize) -> Kind {
        let n = Kind::ALL.len() as isize;
        Kind::ALL[(self as isize + offset).rem_euclid(n) as usize]
    }

    pub fn from_id(id: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.id() == id)
    }
}

/// Per-ear gains for a balance in -1 (left only) ..= 1 (right only).
/// The dominant ear always stays at full level; only the other one is reduced.
pub fn balance_gains(balance: f32) -> (f32, f32) {
    let b = balance.clamp(-1.0, 1.0);
    let quiet = (1.0 - b.abs()).powi(2);
    if b < 0.0 { (1.0, quiet) } else { (quiet, 1.0) }
}

/// Slider position to amplitude, so equal steps sound roughly equal.
pub fn volume_gain(volume: f32) -> f32 {
    volume.clamp(0.0, 1.0).powi(3)
}

struct Rng(u32);

impl Rng {
    /// Uniform in -1..1 (xorshift32).
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as i32 as f32 / 2_147_483_648.0
    }
}

/// One ear's generator. Each ear has its own, so the noise sounds wide
/// instead of sitting in the middle of the head.
struct Channel {
    rng: Rng,
    pink: [f32; 7],
    brown: f32,
    x: [f32; 2],
    y: [f32; 2],
}

impl Channel {
    fn new(seed: u32) -> Self {
        Channel { rng: Rng(seed), pink: [0.0; 7], brown: 0.0, x: [0.0; 2], y: [0.0; 2] }
    }

    /// One sample, scaled so every kind has an RMS of about 0.16.
    fn sample(&mut self, kind: Kind) -> f32 {
        let w = self.rng.next();
        match kind {
            Kind::White => w * 0.277,
            Kind::Pink => {
                // Paul Kellet's pinking filter.
                let p = &mut self.pink;
                p[0] = 0.99886 * p[0] + w * 0.0555179;
                p[1] = 0.99332 * p[1] + w * 0.0750759;
                p[2] = 0.96900 * p[2] + w * 0.153852;
                p[3] = 0.86650 * p[3] + w * 0.3104856;
                p[4] = 0.55000 * p[4] + w * 0.5329522;
                p[5] = -0.7616 * p[5] - w * 0.0168980;
                let sum = p[..6].iter().sum::<f32>() + p[6] + w * 0.5362;
                p[6] = w * 0.115926;
                sum * 0.092
            }
            Kind::Brown => {
                // Leaky integrator; the leak keeps inaudible rumble out.
                self.brown = 0.99 * self.brown + w * 0.1;
                self.brown * 0.391
            }
            Kind::High => {
                // Second-order Butterworth high-pass at 4 kHz.
                const B0: f32 = 0.689_306;
                const A1: f32 = -1.279_632;
                const A2: f32 = 0.477_592;
                let y = B0 * (w - 2.0 * self.x[0] + self.x[1])
                    - A1 * self.y[0]
                    - A2 * self.y[1];
                self.x = [w, self.x[0]];
                self.y = [y, self.y[0]];
                y * 0.31
            }
        }
    }
}

/// What the engine should be moving towards.
#[derive(Clone, Copy)]
pub struct Target {
    pub playing: bool,
    pub kind: Kind,
    pub volume: f32,
    pub balance: f32,
}

pub struct Engine {
    channels: [Channel; 2],
    mix: [f32; 4],
    gain: [f32; 2],
}

/// Per-sample smoothing, about 40 ms to settle most of the way: no clicks.
const SMOOTH: f32 = 1.0 / (0.04 * RATE as f32);

impl Engine {
    pub fn new(seed: u32) -> Self {
        let seed = seed | 1;
        Engine {
            channels: [Channel::new(seed), Channel::new(seed.rotate_left(16) ^ 0x9E37_79B9 | 1)],
            mix: [0.0; 4],
            gain: [0.0; 2],
        }
    }

    /// Fill interleaved little-endian stereo f32 frames.
    pub fn fill(&mut self, out: &mut [u8], target: Target) {
        let level = if target.playing { volume_gain(target.volume) } else { 0.0 };
        let (l, r) = balance_gains(target.balance);
        let goal = [level * l, level * r];

        for frame in out.chunks_exact_mut(8) {
            for (i, m) in self.mix.iter_mut().enumerate() {
                let want = if i == target.kind as usize { 1.0 } else { 0.0 };
                *m += (want - *m) * SMOOTH;
                if want == 0.0 && *m < 1e-4 {
                    *m = 0.0;
                }
            }
            for (c, bytes) in frame.chunks_exact_mut(4).enumerate() {
                self.gain[c] += (goal[c] - self.gain[c]) * SMOOTH;
                if goal[c] == 0.0 && self.gain[c] < 1e-6 {
                    self.gain[c] = 0.0;
                }
                let mut s = 0.0;
                for kind in Kind::ALL {
                    let m = self.mix[kind as usize];
                    if m > 0.0 {
                        s += m * self.channels[c].sample(kind);
                    }
                }
                let s = (s * self.gain[c]).clamp(-1.0, 1.0);
                bytes.copy_from_slice(&s.to_le_bytes());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(e: &mut Engine, seconds: f32, t: Target) -> Vec<[f32; 2]> {
        let mut buf = vec![0u8; (seconds * RATE as f32) as usize * 8];
        e.fill(&mut buf, t);
        buf.chunks_exact(8)
            .map(|f| {
                [
                    f32::from_le_bytes(f[..4].try_into().unwrap()),
                    f32::from_le_bytes(f[4..].try_into().unwrap()),
                ]
            })
            .collect()
    }

    fn rms(s: &[[f32; 2]], c: usize) -> f32 {
        (s.iter().map(|f| f[c] * f[c]).sum::<f32>() / s.len() as f32).sqrt()
    }

    fn at(kind: Kind, balance: f32) -> Target {
        Target { playing: true, kind, volume: 1.0, balance }
    }

    #[test]
    fn kinds_are_level_matched() {
        for kind in Kind::ALL {
            let mut e = Engine::new(1234);
            render(&mut e, 1.0, at(kind, 0.0));
            let s = render(&mut e, 10.0, at(kind, 0.0));
            for c in 0..2 {
                let r = rms(&s, c);
                println!("{kind:?} ch{c} rms {r}");
                assert!((0.145..0.175).contains(&r), "{kind:?} rms {r}");
            }
        }
    }

    #[test]
    fn balance_favours_the_chosen_side() {
        for (b, loud, quiet) in [(-0.5, 0, 1), (0.5, 1, 0)] {
            let mut e = Engine::new(99);
            render(&mut e, 1.0, at(Kind::Pink, b));
            let s = render(&mut e, 5.0, at(Kind::Pink, b));
            let ratio = rms(&s, quiet) / rms(&s, loud);
            assert!((0.22..0.28).contains(&ratio), "ratio {ratio}");
        }
        for (b, silent) in [(-1.0, 1), (1.0, 0)] {
            let mut e = Engine::new(99);
            let s = render(&mut e, 2.0, at(Kind::White, b));
            assert_eq!(rms(&s, silent), 0.0);
            assert!(rms(&s, 1 - silent) > 0.1);
        }
    }

    #[test]
    fn pausing_fades_to_silence() {
        let mut e = Engine::new(7);
        let mut t = at(Kind::White, 0.0);
        render(&mut e, 1.0, t);
        t.playing = false;
        let s = render(&mut e, 1.0, t);
        assert!(rms(&s[..480], 0) > 0.05, "should fade, not cut");
        assert_eq!(rms(&s[40_000..], 0), 0.0);
    }
}
