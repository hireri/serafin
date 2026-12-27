//! Equalizer and sound effects: ten peaking bands, bass and loudness shelves, preamp, stereo width and balance.
//! `Eq` is the saved setting; `Dsp` runs it inside the output callback, so it is the same on every platform.

use serde::{Deserialize, Serialize};

pub const BANDS: usize = 10;
pub const FREQS: [f32; BANDS] = [31., 63., 125., 250., 500., 1000., 2000., 4000., 8000., 16000.];
/// Band, preamp and bass limits in dB.
pub const RANGE: f32 = 12.;
/// Bands sit an octave apart; filters 1.5 octaves wide overlap enough that the solved curve stays flat between them.
const OCTAVES: f64 = 1.5;
const Q: f64 = 1.41;
/// Biquads per `Eq`: the bands, then bass, then the two loudness shelves.
const STAGES: usize = BANDS + 3;

pub const PRESETS: [(&str, [f32; BANDS]); 11] = [
    ("Flat", [0.; BANDS]),
    ("Bass boost", [6., 5., 4., 2., 0., 0., 0., 0., 0., 0.]),
    ("Bass cut", [-6., -5., -4., -2., 0., 0., 0., 0., 0., 0.]),
    ("Treble", [0., 0., 0., 0., 0., 1., 2., 4., 5., 6.]),
    ("Vocal", [-3., -2., -1., 1., 3., 4., 3., 1., 0., -1.]),
    ("Rock", [5., 4., 2., -1., -2., -1., 2., 4., 5., 5.]),
    ("Pop", [-1., 2., 4., 4., 2., 0., -1., -1., 1., 2.]),
    ("Jazz", [3., 2., 1., 2., -2., -2., 0., 1., 2., 3.]),
    ("Classical", [4., 3., 2., 1., -1., -1., 0., 2., 3., 4.]),
    ("Electronic", [5., 4., 1., 0., -2., 2., 1., 1., 4., 5.]),
    ("Hip-hop", [5., 4., 1., 3., -1., -1., 1., -1., 2., 3.]),
];

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Eq {
    pub on: bool,
    pub bands: [f32; BANDS],
    /// dB.
    pub preamp: f32,
    /// Low shelf at 90 Hz, 0..=RANGE dB.
    pub bass: f32,
    pub loud: bool,
    /// 0 leaves the stereo image alone, 1 doubles the side signal.
    pub spatial: f32,
    /// -1 all left, 1 all right.
    pub balance: f32,
}

impl Default for Eq {
    fn default() -> Self {
        Eq { on: true, bands: [0.; BANDS], preamp: 0., bass: 0., loud: false, spatial: 0., balance: 0. }
    }
}

impl Eq {
    /// Changes nothing audible, so the callback can skip it.
    pub fn neutral(&self) -> bool {
        !self.on || (self.bands.iter().all(|b| *b == 0.) && self.preamp == 0. && self.bass == 0. && !self.loud && self.spatial == 0. && self.balance == 0.)
    }

    /// Pulls values from an old or hand-edited file back into range.
    pub fn sanitize(&mut self) {
        let ok = |v: f32, lo: f32, hi: f32| if v.is_finite() { v.clamp(lo, hi) } else { 0. };
        self.bands = clamp_bands(self.bands);
        self.preamp = ok(self.preamp, -RANGE, RANGE);
        self.bass = ok(self.bass, 0., RANGE);
        self.spatial = ok(self.spatial, 0., 1.);
        self.balance = ok(self.balance, -1., 1.);
    }

    /// Filter gains that make the combined response pass through the band settings. Neighbouring peaking filters
    /// overlap and add, so applying the settings directly would give a lumpy curve far above the faders.
    /// Solved in dB with the unit-gain overlap matrix, then refined against the exact filters.
    fn gains(&self, rate: f32, inv: &Mat) -> [f32; BANDS] {
        if self.bands.iter().all(|b| *b == 0.) {
            return [0.; BANDS];
        }
        let want = self.bands.map(|b| b as f64);
        let mut g = mul(inv, &want);
        for _ in 0..2 {
            let got: [f64; BANDS] = std::array::from_fn(|i| (0..BANDS).map(|j| Coef::peak(FREQS[j], g[j] as f32, rate).db(FREQS[i] as f64, rate as f64)).sum());
            let fix = mul(inv, &std::array::from_fn(|i| want[i] - got[i]));
            g = std::array::from_fn(|i| (g[i] + fix[i]).clamp(-40., 40.));
        }
        g.map(|v| if v.abs() < 0.01 { 0. } else { v as f32 })
    }

    fn stages(&self, rate: f32, inv: &Mat) -> [Option<Coef>; STAGES] {
        let mut s = [None; STAGES];
        for (i, g) in self.gains(rate, inv).into_iter().enumerate() {
            s[i] = (g != 0.).then(|| Coef::peak(FREQS[i], g, rate));
        }
        s[BANDS] = (self.bass != 0.).then(|| Coef::low(90., self.bass, rate));
        if self.loud {
            s[BANDS + 1] = Some(Coef::low(80., 5., rate));
            s[BANDS + 2] = Some(Coef::high(9000., 3., rate));
        }
        s
    }

    /// Combined gain of the bands and shelves at each frequency, in dB, for the curves the panel draws.
    pub fn response(&self, hz: &[f32]) -> Vec<f32> {
        static INV: std::sync::OnceLock<Mat> = std::sync::OnceLock::new();
        let rate = 48_000.;
        let stages = self.stages(rate, INV.get_or_init(|| inverse(rate)));
        hz.iter().map(|h| stages.iter().flatten().map(|c| c.db(*h as f64, rate as f64)).sum::<f64>() as f32).collect()
    }
}

/// Where the simple equalizer's pad stands, and its bass boost. Each mode keeps its own settings; the switch is shared.
#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tone {
    /// -1 warmer, 1 brighter.
    pub x: f32,
    /// -1 voices back, 1 voices up.
    pub y: f32,
    /// Bass boost, 0..=RANGE dB.
    pub low: f32,
}

impl Tone {
    pub fn sanitize(&mut self) {
        let ok = |v: f32, lo: f32| if v.is_finite() { v.clamp(lo, 1.) } else { 0. };
        (self.x, self.y) = (ok(self.x, -1.), ok(self.y, -1.));
        self.low = if self.low.is_finite() { self.low.clamp(0., RANGE) } else { 0. };
    }

    /// dB of the pad at a place on the scale, 0 at 31 Hz to 9 at 16 kHz: a tilt and a hump, 6 dB each at most.
    pub fn at(&self, u: f32) -> f32 {
        6. * (self.x * ((u - 5.) / 1.8).tanh() + self.y * (-((u - 5.) / 1.9).powi(2)).exp())
    }

    fn name(&self) -> String {
        let x = if self.x < -0.05 { "Warmer" } else if self.x > 0.05 { "Brighter" } else { "" };
        let y = if self.y > 0.05 { "voices up" } else if self.y < -0.05 { "voices back" } else { "" };
        match (x, y) {
            ("", "") => if self.low > 0. { "Bass boost" } else { "Flat" }.into(),
            (x, "") => x.into(),
            ("", y) => format!("V{}", &y[1..]),
            (x, y) => format!("{x}, {y}"),
        }
    }
}

impl crate::settings::Opts {
    /// Until it is chosen: simple, unless the advanced equalizer holds something, so no one's sound changes on update.
    pub fn eq_simple(&self) -> bool {
        self.eq_mode.unwrap_or_else(|| Eq { on: true, ..self.eq }.neutral())
    }

    pub fn set_eq_simple(&mut self, simple: bool) {
        self.eq_mode = Some(simple);
    }

    /// The equalizer that must be playing.
    pub fn eq_now(&self) -> Eq {
        if !self.eq_simple() {
            return self.eq;
        }
        let bands = clamp_bands(std::array::from_fn(|u| self.eq_tone.at(u as f32)));
        Eq { on: self.eq.on, bands, bass: self.eq_tone.low, ..Eq::default() }
    }

    /// Short name of what is playing, for subtitles.
    pub fn eq_name(&self) -> String {
        if !self.eq.on {
            "Off".into()
        } else if self.eq_simple() {
            self.eq_tone.name()
        } else if self.eq.neutral() {
            "Flat".into()
        } else {
            let user = self.eq_presets.iter().map(|p| (p.0.as_str(), p.1));
            user.chain(PRESETS).find(|p| p.1 == self.eq.bands).map_or("Custom", |p| p.0).into()
        }
    }
}

pub fn clamp_bands(b: [f32; BANDS]) -> [f32; BANDS] {
    b.map(|v| if v.is_finite() { v.clamp(-RANGE, RANGE) } else { 0. })
}

type Mat = [[f64; BANDS]; BANDS];

fn mul(m: &Mat, v: &[f64; BANDS]) -> [f64; BANDS] {
    std::array::from_fn(|i| (0..BANDS).map(|j| m[i][j] * v[j]).sum())
}

/// Inverse of the matrix whose column j is band j's unit-gain response at every band centre (Gauss-Jordan, pivoting).
fn inverse(rate: f32) -> Mat {
    let mut a: Mat = std::array::from_fn(|i| std::array::from_fn(|j| Coef::peak(FREQS[j], 6., rate).db(FREQS[i] as f64, rate as f64) / 6.));
    let mut b: Mat = std::array::from_fn(|i| std::array::from_fn(|j| (i == j) as u8 as f64));
    for c in 0..BANDS {
        let p = (c..BANDS).max_by(|x, y| a[*x][c].abs().total_cmp(&a[*y][c].abs())).unwrap();
        (a.swap(c, p), b.swap(c, p));
        let d = a[c][c];
        for j in 0..BANDS {
            (a[c][j] /= d, b[c][j] /= d);
        }
        for i in (0..BANDS).filter(|i| *i != c) {
            let f = a[i][c];
            for j in 0..BANDS {
                (a[i][j] -= f * a[c][j], b[i][j] -= f * b[c][j]);
            }
        }
    }
    b
}

#[derive(Clone, Copy)]
struct Coef {
    b: [f64; 3],
    a: [f64; 2],
}

impl Coef {
    fn norm(b: [f64; 3], a: [f64; 3]) -> Coef {
        Coef { b: [b[0] / a[0], b[1] / a[0], b[2] / a[0]], a: [a[1] / a[0], a[2] / a[0]] }
    }

    /// RBJ cookbook parts shared by every filter: (cos w0, alpha for Q, A).
    fn parts(hz: f32, db: f32, rate: f32, q: f64) -> (f64, f64, f64) {
        let w = 2. * std::f64::consts::PI * (hz as f64).min(rate as f64 * 0.45) / rate as f64;
        (w.cos(), w.sin() / (2. * q), 10f64.powf(db as f64 / 40.))
    }

    fn peak(hz: f32, db: f32, rate: f32) -> Coef {
        let (c, _, a) = Coef::parts(hz, db, rate, Q);
        // Width given in octaves rather than Q: the bilinear transform squeezes filters near Nyquist, and this form
        // widens alpha to cancel it, so the 8k and 16k bands overlap like the low ones instead of leaving a gap.
        let w = 2. * std::f64::consts::PI * (hz as f64).min(rate as f64 * 0.45) / rate as f64;
        let al = w.sin() * (std::f64::consts::LN_2 / 2. * OCTAVES * w / w.sin()).sinh();
        Coef::norm([1. + al * a, -2. * c, 1. - al * a], [1. + al / a, -2. * c, 1. - al / a])
    }

    /// Shelves with slope 1, where alpha is sin(w0) / sqrt(2).
    fn low(hz: f32, db: f32, rate: f32) -> Coef {
        let (c, al, a) = Coef::parts(hz, db, rate, std::f64::consts::FRAC_1_SQRT_2);
        let k = 2. * a.sqrt() * al;
        Coef::norm(
            [a * ((a + 1.) - (a - 1.) * c + k), 2. * a * ((a - 1.) - (a + 1.) * c), a * ((a + 1.) - (a - 1.) * c - k)],
            [(a + 1.) + (a - 1.) * c + k, -2. * ((a - 1.) + (a + 1.) * c), (a + 1.) + (a - 1.) * c - k],
        )
    }

    fn high(hz: f32, db: f32, rate: f32) -> Coef {
        let (c, al, a) = Coef::parts(hz, db, rate, std::f64::consts::FRAC_1_SQRT_2);
        let k = 2. * a.sqrt() * al;
        Coef::norm(
            [a * ((a + 1.) + (a - 1.) * c + k), -2. * a * ((a - 1.) + (a + 1.) * c), a * ((a + 1.) + (a - 1.) * c - k)],
            [(a + 1.) - (a - 1.) * c + k, 2. * ((a - 1.) - (a + 1.) * c), (a + 1.) - (a - 1.) * c - k],
        )
    }

    fn db(&self, hz: f64, rate: f64) -> f64 {
        let w = 2. * std::f64::consts::PI * hz / rate;
        let (c1, s1, c2, s2) = (w.cos(), -w.sin(), (2. * w).cos(), -(2. * w).sin());
        let num = (self.b[0] + self.b[1] * c1 + self.b[2] * c2, self.b[1] * s1 + self.b[2] * s2);
        let den = (1. + self.a[0] * c1 + self.a[1] * c2, self.a[0] * s1 + self.a[1] * s2);
        10. * ((num.0 * num.0 + num.1 * num.1) / (den.0 * den.0 + den.1 * den.1)).log10()
    }
}

/// Filter state for one output stream.
pub struct Dsp {
    rate: f32,
    ch: usize,
    eq: Eq,
    stages: [Option<Coef>; STAGES],
    inv: Mat,
    /// Transposed direct form II memory, per stage and channel.
    z: Vec<[f64; 2]>,
    gain: f64,
    balance: [f32; 2],
}

impl Dsp {
    pub fn new(rate: u32, ch: usize) -> Dsp {
        let mut d = Dsp { rate: rate as f32, ch, eq: Eq::default(), stages: [None; STAGES], inv: inverse(rate as f32), z: vec![[0.; 2]; STAGES * ch], gain: 1., balance: [1.; 2] };
        d.set(Eq::default());
        d
    }

    pub fn set(&mut self, eq: Eq) {
        self.eq = eq;
        self.stages = eq.stages(self.rate, &self.inv);
        // A stage that was off has stale memory; start it from silence instead of replaying old audio.
        for (i, s) in self.stages.iter().enumerate() {
            if s.is_none() {
                self.z[i * self.ch..(i + 1) * self.ch].fill([0.; 2]);
            }
        }
        self.gain = 10f64.powf(eq.preamp as f64 / 20.);
        self.balance = [1. - eq.balance.max(0.), 1. + eq.balance.min(0.)];
    }

    /// Filters interleaved frames in place.
    pub fn process(&mut self, buf: &mut [f32]) {
        if self.eq.neutral() {
            return;
        }
        let ch = self.ch;
        for frame in buf.chunks_exact_mut(ch) {
            for (c, s) in frame.iter_mut().enumerate() {
                let mut x = *s as f64 * self.gain;
                for (i, st) in self.stages.iter().enumerate() {
                    let Some(k) = st else { continue };
                    let z = &mut self.z[i * ch + c];
                    let y = k.b[0] * x + z[0];
                    z[0] = k.b[1] * x - k.a[0] * y + z[1];
                    z[1] = k.b[2] * x - k.a[1] * y;
                    x = y;
                }
                *s = x as f32;
            }
            if ch >= 2 {
                if self.eq.spatial > 0. {
                    let (m, s) = ((frame[0] + frame[1]) * 0.5, (frame[0] - frame[1]) * 0.5 * (1. + self.eq.spatial));
                    (frame[0], frame[1]) = (m + s, m - s);
                }
                frame[0] *= self.balance[0];
                frame[1] *= self.balance[1];
            }
            frame.iter_mut().for_each(|s| *s = soft_limit(*s));
        }
    }
}

/// Untouched below 0.9, then a smooth knee that approaches 1, so boosts bend instead of clipping.
fn soft_limit(x: f32) -> f32 {
    const KNEE: f32 = 0.9;
    let a = x.abs();
    if a <= KNEE {
        x
    } else {
        x.signum() * (KNEE + (1. - KNEE) * ((a - KNEE) / (1. - KNEE)).tanh())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rms_after(eq: Eq, hz: f32, amp: f32) -> f32 {
        let mut d = Dsp::new(48_000, 2);
        d.set(eq);
        let n = 48_000;
        let mut buf: Vec<f32> = (0..n).flat_map(|i| { let v = amp * (2. * std::f32::consts::PI * hz * i as f32 / 48_000.).sin(); [v, v] }).collect();
        d.process(&mut buf);
        let tail = &buf[buf.len() / 2..];
        (tail.iter().map(|v| v * v).sum::<f32>() / tail.len() as f32).sqrt()
    }

    #[test]
    fn tone_fills_the_bands() {
        let bands = |x, y| std::array::from_fn::<f32, BANDS, _>(|u| Tone { x, y, low: 0. }.at(u as f32));
        assert_eq!(bands(0., 0.), [0.; BANDS]);
        let warm = bands(-1., 0.);
        assert!(warm[0] > 0. && warm[9] < 0.);
        for (x, y) in [(1., 1.), (-1., 1.), (1., -1.), (-1., -1.)] {
            assert!(bands(x, y).iter().all(|b| b.abs() <= RANGE));
        }
    }

    #[test]
    fn simple_until_the_advanced_one_holds_something() {
        let mut o = crate::settings::Opts::default();
        o.eq.on = false;
        assert!(o.eq_simple());
        o.eq.bass = 3.;
        assert!(!o.eq_simple());
        o.set_eq_simple(true);
        assert!(o.eq_simple());
    }

    #[test]
    fn neutral_is_bit_exact() {
        let mut d = Dsp::new(48_000, 2);
        let mut buf = vec![0.3, -0.5, 0.95, 1.];
        let before = buf.clone();
        d.process(&mut buf);
        assert_eq!(buf, before);
    }

    #[test]
    fn band_boost_matches_its_gain_and_the_curve() {
        let mut eq = Eq::default();
        eq.bands[5] = 6.;
        let amp = 0.1;
        let db = 20. * (rms_after(eq, 1000., amp) / (amp / 2f32.sqrt())).log10();
        assert!((db - 6.).abs() < 0.3, "{db}");
        let r = eq.response(&[1000., 31., 250.]);
        assert!((r[0] - 6.).abs() < 0.1 && r[1].abs() < 0.2 && r[2].abs() < 0.2, "{r:?}");
    }

    #[test]
    fn top_bands_overlap_without_a_gap() {
        let mut eq = Eq::default();
        eq.bands[8] = 12.;
        eq.bands[9] = 12.;
        // Between the 8k and 16k centres the two filters together should still lift clearly (no hole from Nyquist warping).
        let r = eq.response(&[11_300.])[0];
        assert!(r > 8. && r < 14., "{r}");
    }

    #[test]
    fn the_curve_passes_through_every_fader() {
        for bands in [[12., -12., 12., -12., 12., -12., 12., -12., 12., -12.], [12.; BANDS], [-12., -12., 6., 0., 0., 3., -9., 12., 12., 12.]] {
            let eq = Eq { bands, ..Eq::default() };
            let r = eq.response(&FREQS);
            for i in 0..BANDS {
                assert!((r[i] - bands[i]).abs() < 0.4, "band {i}: wanted {} got {}", bands[i], r[i]);
            }
        }
        let flat = Eq { bands: [12.; BANDS], ..Eq::default() };
        let m = flat.response(&[100., 700., 3000., 11_000.]);
        assert!(m.iter().all(|v| *v > 10. && *v < 14.), "{m:?}");
    }

    #[test]
    fn balance_mutes_the_far_side() {
        let mut eq = Eq::default();
        eq.balance = 1.;
        let mut d = Dsp::new(48_000, 2);
        d.set(eq);
        let mut buf = vec![0.5, 0.5];
        d.process(&mut buf);
        assert_eq!(buf, [0., 0.5]);
    }

    #[test]
    fn limiter_never_exceeds_full_scale() {
        for i in 0..400 {
            let x = i as f32 / 40. - 5.;
            assert!(soft_limit(x).abs() <= 1.0);
        }
    }

    #[test]
    fn spatial_widens_only_the_side() {
        let mut eq = Eq::default();
        eq.spatial = 1.;
        let mut d = Dsp::new(48_000, 2);
        d.set(eq);
        let mut buf = vec![0.4, 0.2];
        d.process(&mut buf);
        assert!((buf[0] + buf[1] - 0.6).abs() < 1e-6 && (buf[0] - buf[1] - 0.4).abs() < 1e-6);
    }

    #[test]
    fn out_of_range_bands_stay_finite() {
        let mut d = Dsp::new(48_000, 2);
        d.set(Eq { bands: clamp_bands([1e30; BANDS]), ..Eq::default() });
        let mut buf = vec![0.2; 256];
        d.process(&mut buf);
        assert!(buf.iter().all(|x| x.is_finite()));
        assert_eq!(clamp_bands([f32::NAN; BANDS]), [0.; BANDS]);
    }
}
