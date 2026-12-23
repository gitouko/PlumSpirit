//! v1.4 (parity S35 / S36): Hz Bass Generator (`gen.hz_bass`) — spam so fast that its repeats sound like a tone, in the
//! generation box, on the ported Spiderweb Hz bass engine ([`crate::spiderweb::hzbass`], the port of Spiderweb's
//! `hzbass.py`; its own front end and its BASS preview are not used). The box is a custom shape filled with spam whose
//! every repeat is one wave of the tone: `gate = BPM / (60 × Hz)` beats, on one grid from tick 0, so every key of the
//! box is in step and the tone is exact.
//!
//! The tone is the key (and cents) set here, worked out for the song's
//! tempo at the box start (or the BPM you set). Functions (`c01` – `c20`):
//!
//! * gates: c01 every gate a whole tick (the tone a little off), c02 whole
//!   ticks only while that is close enough to the tone (Auto, in cents);
//! * notes: c03 every selected note is a tone of its own (its key, start and length; the box grows to hold them), c04
//!   slides from a tone into the next one that starts soon after it ends (without selected notes: the box's tone slides
//!   to another key half-way), c20 every tone with a parallel tone some keys above or below (a chord of two tones);
//! * effects (Spiderweb's synth window lines, each a ramp over the box or a rise-and-fall repeating every few beats
//!   like an LFO): c05 slant, c06 groups, c07 off pitch, c08 noisy, c09 vibrato, c10 pitch bend (the timbre: keys
//!   hitting at different spots of the wave), c11 volume, c12 sweep, c13 wah, c14 tremolo, c15 octave (how hard the
//!   keys hit), c16 sine, c17 square, c18 saw, c19 triangle (hits per wave shaped like the wave: fewer overtones, more
//!   notes); how strong the repeating effects are from the box start to its end is a setting of its own.

use super::super::param::*;
use super::super::registry::{BuildCtx, ToolDef, ToolSpec};
use super::super::source::Source;
use super::super::{Kernel, TransformError};
use super::pen::{Brush, Draw};
use super::{Frame, Shapes};
use crate::json::Value;
use crate::midi::group_digits;
use crate::spiderweb::hzbass::{self, FX, LOOP, SUB, TUNE};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

pub const HZ_BASS: ToolDef = ToolDef { id: "gen.hz_bass", spec: hz_spec, build: hz_build };

pub const FUNCTIONS: &[(&str, &str, u16)] = &[
    ("c01_whole_tick_gates", "Whole-Tick Gates", 10),
    ("c02_auto_gates", "Auto Gates", 20),
    ("c03_tones_from_notes", "Tones From Selected Notes", 30),
    ("c04_slides", "Slides Between Tones", 40),
    ("c05_slant", "Slant", 50),
    ("c06_groups", "Groups", 60),
    ("c07_offpitch", "Off Pitch", 70),
    ("c08_noisy", "Noisy", 80),
    ("c09_vibrato", "Vibrato", 90),
    ("c10_pitch", "Pitch Bend", 100),
    ("c11_volume", "Volume", 110),
    ("c12_sweep", "Sweep", 120),
    ("c13_wah", "Wah", 130),
    ("c14_tremolo", "Tremolo", 140),
    ("c15_octave", "Octave", 150),
    ("c16_sine", "Sine Wave", 160),
    ("c17_square", "Square Wave", 170),
    ("c18_saw", "Saw Wave", 180),
    ("c19_triangle", "Triangle Wave", 190),
    ("c20_parallel", "Parallel Tone", 200),
];

/// The effect functions in [`FX`] order (c05 – c19) with their starting values (from, to; percent).
const EFFECTS: [(&str, f64, f64); 15] = [
    ("c05_slant", 0.0, 50.0),
    ("c06_groups", 40.0, 40.0),
    ("c07_offpitch", 20.0, 20.0),
    ("c08_noisy", 10.0, 10.0),
    ("c09_vibrato", 30.0, 30.0),
    ("c10_pitch", 50.0, 75.0),
    ("c11_volume", 100.0, 30.0),
    ("c12_sweep", 0.0, 100.0),
    ("c13_wah", 0.0, 60.0),
    ("c14_tremolo", 30.0, 30.0),
    ("c15_octave", 50.0, 50.0),
    ("c16_sine", 100.0, 100.0),
    ("c17_square", 100.0, 100.0),
    ("c18_saw", 100.0, 100.0),
    ("c19_triangle", 100.0, 100.0),
];

/// The farthest box end (ticks) the waves are worked out for.
pub const FARTHEST: u64 = 1 << 52;
/// Most tones read from the selection (c03).
pub const MAX_TONES: usize = 4096;

const SHAPES: &[&str] = &["Box", "Ellipse", "Diamond"];

fn hz_spec() -> ToolSpec {
    let mut own = vec![
        int("hz.key", "Tone key", 0, 255, 33),
        float("hz.cents", "Tone cents", -TUNE, TUNE, 0.0, "¢"),
        float("hz.bpm", "Tuned for (0: the song's tempo)", 0.0, 10_000.0, 0.0, "BPM"),
        choice("hz.shape", "Shape", SHAPES, 0),
        flag("c01_whole_tick_gates", "Whole-Tick Gates", false),
        flag("c02_auto_gates", "Auto Gates", false),
        float("c02_auto_gates.cents", "Whole ticks while within", 0.0, hzbass::AUTO_MOST, 10.0, "¢"),
        flag("c03_tones_from_notes", "Tones From Selected Notes", false),
        flag("c04_slides", "Slides Between Tones", false),
        float("c04_slides.gap", "Slide over gaps up to", 0.0, 16.0, 0.5, "beats"),
        float("c04_slides.out", "Lead out", 0.0, 16.0, 0.125, "beats"),
        float("c04_slides.in", "Lead in", 0.0, 16.0, 0.125, "beats"),
        int("c04_slides.key", "Without selected notes: slide to key", 0, 255, 45),
        float("hz.lfo_from", "Repeating effects' strength at the start", 0.0, 100.0, 100.0, "%"),
        float("hz.lfo_to", "Repeating effects' strength at the end", 0.0, 100.0, 100.0, "%"),
    ];
    for (id, from, to) in EFFECTS {
        own.push(flag(id, name_of(id), false));
        own.push(float(leak(format!("{id}.from")), "At the start", 0.0, 100.0, from, "%"));
        own.push(float(leak(format!("{id}.to")), "At the end (or the peak)", 0.0, 100.0, to, "%"));
        own.push(float(leak(format!("{id}.repeat")), "Repeat every (0: once over the box)", 0.0, LOOP.1, 0.0, "beats"));
    }
    own.extend([
        flag("c20_parallel", "Parallel Tone", false),
        int("c20_parallel.keys", "Keys above (below: negative)", -24, 24, 7),
    ]);
    with_help(&mut own, HELP);
    with_help(&mut own, &effect_help());
    super::spec(
        "gen.hz_bass",
        "Hz Bass Generator",
        "Fills the generation box with spam so fast that its repeats sound like a tone (Spiderweb's Hz bass): the tone's key, slides, and the synth's effects.",
        own,
        FUNCTIONS,
    )
}

/// A parameter key made once (spec keys are `&'static str`; the set is fixed, so each is leaked once per process).
fn leak(s: String) -> &'static str {
    static KEYS: OnceLock<Mutex<Vec<&'static str>>> = OnceLock::new();
    let keys = KEYS.get_or_init(|| Mutex::new(Vec::new()));
    let mut k = keys.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(x) = k.iter().find(|x| **x == s) {
        return x;
    }
    let x: &'static str = Box::leak(s.into_boxed_str());
    k.push(x);
    x
}

fn name_of(id: &str) -> &'static str {
    FUNCTIONS.iter().find(|f| f.0 == id).map_or("", |f| f.1)
}

const HELP: &[(&str, &str)] = &[
    ("hz.key", "The key whose tone the repeats make (33 = A1, 55 Hz); every key of the box repeats at that rate."),
    ("hz.cents", "Tunes the tone up or down (100 cents = one key)."),
    ("hz.bpm", "The tempo the gates are worked out for: 0 takes the song's tempo at the box start."),
    ("hz.shape", "The outline filled with the repeats."),
    (
        "c01_whole_tick_gates",
        "Every gate a whole tick: steadier notes, the tone a little off (the higher PPQN × BPM, the less).",
    ),
    (
        "c02_auto_gates",
        "Whole-tick gates while a held tone stays close enough to its exact pitch, mixed ones otherwise (slides always mixed).",
    ),
    ("c02_auto_gates.cents", "How far off (in cents) whole-tick gates may make a held tone."),
    (
        "c03_tones_from_notes",
        "Every selected note is a tone: its key, start and length (up to 4,096); the box grows to hold them. Nothing sounds where no tone is.",
    ),
    (
        "c04_slides",
        "A tone glides into the next one when that starts soon after it ends (the wave getting shorter or longer on the way).",
    ),
    ("c04_slides.gap", "The longest gap between two tones that still slides."),
    ("c04_slides.out", "How long before its end a tone starts to glide."),
    ("c04_slides.in", "How long after its start the next tone is reached."),
    ("c04_slides.key", "With no selected notes the box's tone slides to this key half-way through the box."),
    ("hz.lfo_from", "How strong the repeating effects are at the box start (0: as if off, 100: as set)."),
    ("hz.lfo_to", "How strong the repeating effects are at the box end."),
    (
        "c20_parallel",
        "Every tone sounds with a second tone some keys away, on the same keys of the box (a chord of two tones; more notes).",
    ),
    ("c20_parallel.keys", "How many keys above the tone the parallel tone is (negative: below)."),
];

/// Per effect: what it does (Spiderweb's `hzbass.py`), and its three settings.
fn effect_help() -> Vec<(&'static str, &'static str)> {
    let what: [&'static str; 15] = [
        "Every key starts its repeats a bit later than the key below it: the keys spread over this share of one wave.",
        "The keys take turns in groups spread evenly over the wave (more groups the higher the value).",
        "Every key repeats a little faster or slower than the tone: the keys drift apart and meet again.",
        "Every repeat of every key is late by a random bit, up to this share of one wave.",
        "The tone itself goes up and down, by this share of its vibrato depth.",
        "Bends the tone: 50 % as placed, 100 % / 0 % twelve keys up / down.",
        "How loud the repeats are (100 %: the generator's velocity; very soft repeats are left out).",
        "A bump of loudness over the keys: 0 % the lowest key, 100 % the highest.",
        "Loud and quiet stripes over the keys, more of them the higher the value.",
        "Every key louder and quieter in turn, faster the higher the value.",
        "Every other repeat softer: the tone an octave below comes in.",
        "Every key hits up to 16 times a wave, as hard as a sine wave there (fewer overtones; up to 16 times the notes).",
        "Every key hits up to 16 times a wave, as hard as a square wave there (every second overtone out; more notes).",
        "Every key hits up to 16 times a wave, as hard as a saw wave there (overtones tilted; more notes).",
        "Every key hits up to 16 times a wave, as hard as a triangle wave there (every second overtone out; more notes).",
    ];
    let mut out = Vec::new();
    for ((id, _, _), w) in EFFECTS.iter().zip(what) {
        out.push((*id, w));
        out.push((leak(format!("{id}.from")), "The effect's value at the box start (or where each repeat starts)."));
        out.push((
            leak(format!("{id}.to")),
            "The value at the box end; repeating: at the middle of each repeat, back at the start value at its end.",
        ));
        out.push((
            leak(format!("{id}.repeat")),
            "Repeats the effect's rise and fall every this many beats, like an LFO (0: one ramp over the whole box).",
        ));
    }
    out
}

/// The settings, read once.
struct Cfg {
    on: [bool; 20],
    key: i64,
    cents: f64,
    bpm: f64,
    shape: usize,
    auto: f64,
    slide: (f64, f64, f64),
    fx: Vec<(f64, f64, f64)>,
    strength: (f64, f64),
    slide_key: i64,
    parallel: i64,
}

impl Cfg {
    fn on(&self, n: usize) -> bool {
        self.on[n - 1]
    }
}

/// `[[a, b], …]` as a JSON array.
fn pairs(v: &[[f64; 2]]) -> Value {
    Value::Arr(v.iter().map(|p| Value::Arr(vec![Value::Num(p[0]), Value::Num(p[1])])).collect())
}

/// One placed tone: start and length in beats from the box's left edge.
type Tone = (f64, f64, i64);

struct HzGen {
    cfg: Cfg,
    built: OnceLock<Result<Arc<Vec<[i64; 4]>>, TransformError>>,
    tones: Mutex<Option<Vec<Tone>>>,
    sourced: AtomicBool,
}

impl HzGen {
    /// The Hz settings (`sh["hz"]`) for a box `w` beats wide.
    fn hz(&self, w: f64, tones: &[Tone]) -> Value {
        let c = &self.cfg;
        let mut hz = Value::obj();
        hz.set("key", Value::Num(c.key as f64));
        hz.set("cents", Value::Num(c.cents));
        hz.set("bpm", Value::Num(c.bpm));
        if c.on(1) {
            hz.set("fixed", Value::Bool(true));
        } else if c.on(2) {
            hz.set("auto", Value::Num(c.auto));
        }
        let mut fx = Value::obj();
        let mut loops = Value::obj();
        let mut amount = Value::obj();
        for (k, (name, &(from, to, every))) in FX.iter().zip(&c.fx).enumerate() {
            if !c.on(5 + k) {
                continue;
            }
            let (a, b) = (from / 100.0, to / 100.0);
            if every > 0.0 {
                let l = every.clamp(LOOP.0, LOOP.1);
                fx.set(name, pairs(&[[0.0, a], [l / 2.0, b], [l, a]]));
                loops.set(name, Value::Num(l));
                if c.strength != (100.0, 100.0) {
                    amount.set(name, pairs(&[[0.0, c.strength.0 / 100.0], [w, c.strength.1 / 100.0]]));
                }
            } else {
                fx.set(name, pairs(&[[0.0, a], [w, b]]));
            }
        }
        hz.set("fx", fx);
        hz.set("loop", loops);
        hz.set("amount", amount);
        {
            // c20: each tone's parallel tone after all the tones (ids after theirs), never sliding.
            let n = tones.len();
            let all: Vec<(f64, f64, i64, bool)> = tones
                .iter()
                .map(|&(t, l, k)| (t, l, k, true))
                .chain(
                    tones.iter().filter(|_| c.on(20)).map(|&(t, l, k)| (t, l, (k + c.parallel).clamp(0, 255), false)),
                )
                .collect();
            let mut list = Vec::with_capacity(all.len());
            for (i, &(t, len, key, own)) in all.iter().enumerate() {
                let mut o = Value::obj();
                o.set("t", Value::Num(t));
                o.set("len", Value::Num(len));
                o.set("key", Value::Num(key as f64));
                o.set("cents", Value::Num(c.cents));
                o.set("id", Value::Num((i + 1) as f64));
                if c.on(4)
                    && own
                    && let Some(j) = tones[(i + 1).min(n)..]
                        .iter()
                        .position(|n| n.0 >= t + len - 1e-9 && n.0 - (t + len) <= c.slide.0 + 1e-9)
                {
                    let mut s = Value::obj();
                    s.set("id", Value::Num((i + 2 + j) as f64));
                    s.set("out", Value::Num(c.slide.1.min(len)));
                    s.set("in", Value::Num(c.slide.2.min(tones[i + 1 + j].1)));
                    o.set("to", Value::Arr(vec![s]));
                }
                list.push(o);
            }
            hz.set("tones", Value::Arr(list));
            hz.set("grow", Value::Bool(true));
        }
        hz
    }

    fn build(&self, f: &Frame) -> Result<Vec<[i64; 4]>, TransformError> {
        let c = &self.cfg;
        let ppq = f.ppq.max(1) as f64;
        let tones = if c.on(3) {
            let t = self.tones.lock().ok().and_then(|t| t.clone()).unwrap_or_default();
            if t.is_empty() {
                return Ok(Vec::new());
            }
            Some(t)
        } else {
            None
        };
        // Exact waves need exact ticks: a box past 2^52 ticks is refused.
        if f.t1 > FARTHEST {
            return Err(TransformError::Invalid(format!(
                "The Hz bass needs its box before tick {} (its waves are worked out exactly there).",
                group_digits(FARTHEST)
            )));
        }
        let (mut x0, mut x1) = (f.t0 as f64 / ppq, f.t1 as f64 / ppq);
        if let Some(t) = &tones {
            // The box from the first tone to the last one's end.
            let first = t.iter().map(|n| n.0).fold(f64::MAX, f64::min);
            let last = t.iter().map(|n| n.0 + n.1).fold(f64::MIN, f64::max);
            x0 = first;
            x1 = last.max(first + 1e-6);
        }
        let w = (x1 - x0).max(1e-6);
        // Without selected tones: one tone held over the whole box (the engine's effects work on placed tones).
        let tones: Vec<Tone> = match tones {
            Some(t) => t.into_iter().map(|(s, l, k)| (s - x0, l, k)).collect(),
            // c04 alone: the box's tone slides to another key half-way.
            None if c.on(4) => vec![(0.0, w / 2.0, c.key), (w / 2.0, w / 2.0, c.slide_key)],
            None => vec![(0.0, w, c.key)],
        };
        // Spiderweb's engine makes the notes in several passes: ask for the room of one note per wave and key (SUB per
        // wave with a waveform on) before it starts.
        let est = self.waves_estimate(f, w, &tones);
        if est >= 1e15 || !crate::memory::room_for::<[i64; 12]>(est as u64) {
            return Err(TransformError::TooLarge(format!(
                "The tone makes about {} notes here, more than fit in this PC's memory. Use a lower tone key, a shorter box or fewer keys.",
                group_digits(est.min(1e18) as u64)
            )));
        }
        // Row k is [k − ½, k + ½) in Spiderweb's shapes.
        let (lo, hi) = (f64::from(f.lo) - 0.5, f64::from(f.hi) + 0.5);
        let mut sh = Value::obj();
        sh.set("kind", Value::Str("custom".into()));
        sh.set("pts", pairs(&[[x0, lo], [x1, lo], [x0, hi]]));
        let mut stroke = Value::obj();
        match c.shape {
            1 => {
                stroke.set("kind", Value::Str("ellipse".into()));
                stroke.set("box", Value::Arr(vec![Value::Num(0.0), Value::Num(0.0), Value::Num(1.0), Value::Num(1.0)]));
            }
            2 => {
                stroke.set("kind", Value::Str("poly".into()));
                stroke.set("pts", pairs(&[[0.5, 0.0], [1.0, 0.5], [0.5, 1.0], [0.0, 0.5], [0.5, 0.0]]));
            }
            _ => {
                stroke.set("kind", Value::Str("poly".into()));
                stroke.set("pts", pairs(&[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0], [0.0, 0.0]]));
            }
        }
        sh.set("strokes", Value::Arr(vec![stroke]));
        sh.set("fill", Value::Str("spam".into()));
        sh.set("gate", Value::Num(hzbass::hz_gate(c.key as f64, c.cents, c.bpm)));
        sh.set("vel0", Value::Num(f64::from(f.brush.vel)));
        sh.set("vel1", Value::Num(f64::from(f.brush.vel)));
        sh.set("hz", self.hz(w, &tones));
        let Some(sh) = crate::spiderweb::clean_shape(&sh) else {
            return Err(TransformError::Invalid("The Hz bass could not be built from these settings.".into()));
        };
        let notes = crate::spiderweb::shape_notes(&sh, f.ppq.max(1) as u32, f.keys.keys() as i64);
        Ok(notes)
    }

    /// About how many notes `tones` make in a box `w` beats long.
    fn waves_estimate(&self, f: &Frame, w: f64, tones: &[Tone]) -> f64 {
        let c = &self.cfg;
        let top = tones.iter().map(|t| t.2).max().unwrap_or(c.key) + c.parallel.max(0);
        let hz = hzbass::hz_of(top.clamp(0, 255) as f64, c.cents);
        let rows = f64::from(f.hi) - f64::from(f.lo) + 1.0;
        let waves = (11..15).any(|k| c.on(5 + k));
        w * 60.0 / c.bpm * hz * rows * if waves { SUB as f64 } else { 1.0 } * if c.on(20) { 2.0 } else { 1.0 }
    }

    fn built(&self, f: &Frame) -> Result<Arc<Vec<[i64; 4]>>, TransformError> {
        if self.cfg.on(3) && !self.sourced.load(Ordering::Acquire) {
            return self.build(f).map(Arc::new);
        }
        self.built.get_or_init(|| self.build(f).map(Arc::new)).clone()
    }
}

impl Shapes for HzGen {
    fn draw(&self, f: &Frame, pen: &mut dyn Draw) -> bool {
        let Ok(notes) = self.built(f) else {
            return true;
        };
        for &[s, e, k, v] in notes.iter() {
            let b = Brush { vel: v.clamp(1, 127) as u8, ..f.brush };
            if e > s && !pen.note(s as f64, e as f64, k, b) {
                return false;
            }
        }
        true
    }

    fn bound(&self, f: &Frame) -> u64 {
        // The selection's tones (c03) are not known yet: an open count.
        if self.cfg.on(3) && !self.sourced.load(Ordering::Acquire) {
            return super::COUNT_CAP + 1;
        }
        self.built(f).map_or(0, |n| n.len() as u64)
    }

    fn source(&self, src: &Source, f: &Frame) -> Result<(), TransformError> {
        if self.cfg.on(3) {
            let ppq = f.ppq.max(1) as f64;
            let mut v: Vec<Tone> = src
                .notes
                .iter()
                .map(|n| (n.start as f64 / ppq, (n.end() - n.start) as f64 / ppq, i64::from(n.pitch)))
                .filter(|n| n.1 > 0.0)
                .collect();
            v.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.2.cmp(&b.2)));
            if v.len() > MAX_TONES {
                return Err(TransformError::TooLarge(format!(
                    "More than {} selected notes: the Hz bass takes at most that many tones.",
                    group_digits(MAX_TONES as u64)
                )));
            }
            if let Ok(mut t) = self.tones.lock() {
                *t = Some(v);
            }
            self.sourced.store(true, Ordering::Release);
        }
        self.built(f).map(|_| ())
    }
}

fn hz_build(p: &Params, b: &BuildCtx) -> Result<Box<dyn Kernel>, TransformError> {
    let mut on = [false; 20];
    for (k, (id, _, _)) in FUNCTIONS.iter().enumerate() {
        on[k] = p.flag(id);
    }
    let mut f = Frame::of(p, b.ctx, b.stats);
    f.step = 1;
    let mut bpm = p.float("hz.bpm");
    if !(bpm > 0.0) {
        let song = (i128::from(f.t0) + b.ctx.shift).clamp(0, i128::from(u64::MAX)) as u64;
        bpm = b.ctx.tempo.as_ref().map_or(120.0, |t| t.bpm_at_tick(song, b.ctx.ppq.max(1)));
    }
    if !(bpm.is_finite() && bpm > 0.0) {
        return Err(TransformError::Invalid("The tempo at the box start is not usable for a tone.".into()));
    }
    let fx = EFFECTS
        .iter()
        .map(|(id, _, _)| {
            (p.float(&format!("{id}.from")), p.float(&format!("{id}.to")), p.float(&format!("{id}.repeat")))
        })
        .collect();
    let g = HzGen {
        cfg: Cfg {
            on,
            key: p.int("hz.key").clamp(0, 255),
            cents: p.float("hz.cents").clamp(-TUNE, TUNE),
            bpm,
            shape: p.choice("hz.shape"),
            auto: p.float("c02_auto_gates.cents"),
            slide: (p.float("c04_slides.gap"), p.float("c04_slides.out"), p.float("c04_slides.in")),
            fx,
            strength: (p.float("hz.lfo_from"), p.float("hz.lfo_to")),
            slide_key: p.int("c04_slides.key").clamp(0, 255),
            parallel: p.int("c20_parallel.keys").clamp(-24, 24),
        },
        built: OnceLock::new(),
        tones: Mutex::new(None),
        sourced: AtomicBool::new(false),
    };
    if !g.cfg.on(3) {
        g.built(&f)?;
    }
    super::kernel_on_ticks(p, b, g)
}
