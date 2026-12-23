//! v1.2 (V12-CLIPPROPS-MASS-CHANGE): Domino-style **Mass Change** of the selected notes — five fields, each one
//! optional change written as Domino writes it:
//!
//! | Field | What it changes | Range |
//! |---|---|---|
//! | **V** Velocity / Value | the note-on velocity | 1 – 127 |
//! | **S** Step | the time from each note's start to the next one's (the first note stays) | ≥ 0 |
//! | **G** Gate | the length | ≥ 1 tick |
//! | **N** Note number | the key | 0 – 127 (0 – 255 in 256-Key Mode) |
//! | **T** Tick | the start, counted from the first selected note | ≥ 0 |
//!
//! A change is `n` (set to n), `n%` (n percent of the value), `*n`, `/n`, `+n`, `-n`, or `=formula` in the shared
//! expression language ([`crate::editor::expr`], V12-EXPR-01) with `x` (the value), `i` (the note's index in time
//! order, from 0) and `n` (the number of notes). Results are rounded half away from zero. Velocity, key and gate are
//! kept inside their ranges; a start that would fall before the song or a step that would become negative refuses the
//! whole change with the reason.
//!
//! Order: Tick, then Step (on the new starts), then Gate, Note and Velocity — every field reads the value the field
//! before it left. An empty field changes nothing; with every field empty there is nothing to do.

use super::expr::Expr;
use super::target::{NoteTarget, note_view};
use super::{EditControl, EditError, PreparedEdit, try_records};
use crate::model::document::PlumDocument;
use crate::model::note::NoteRecord;
use crate::model::project::KeyRange;

/// One field's change.
#[derive(Clone, Debug, PartialEq)]
pub enum MassOp {
    Set(f64),
    Percent(f64),
    Mul(f64),
    Div(f64),
    Add(f64),
    Sub(f64),
    Formula(Expr),
}

/// The fields, in the order they apply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MassField {
    Tick,
    Step,
    Gate,
    Note,
    Velocity,
}

impl MassField {
    pub const ALL: [MassField; 5] =
        [MassField::Velocity, MassField::Step, MassField::Gate, MassField::Note, MassField::Tick];

    /// Domino's letter.
    pub fn letter(self) -> &'static str {
        match self {
            MassField::Velocity => "V",
            MassField::Step => "S",
            MassField::Gate => "G",
            MassField::Note => "N",
            MassField::Tick => "T",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            MassField::Velocity => "Velocity / Value",
            MassField::Step => "Step",
            MassField::Gate => "Gate",
            MassField::Note => "Note number",
            MassField::Tick => "Tick",
        }
    }

    pub fn tip(self) -> &'static str {
        match self {
            MassField::Velocity => "The velocity (1–127).",
            MassField::Step => {
                "The time from each note's start to the next note's start, in ticks; the first note stays."
            }
            MassField::Gate => "The length in ticks (at least 1).",
            MassField::Note => "The key number (60 is middle C).",
            MassField::Tick => "The start in ticks, counted from the first selected note.",
        }
    }
}

/// Parses one field: empty → `None`.
pub fn parse_op(text: &str) -> Result<Option<MassOp>, String> {
    let t = text.trim();
    if t.is_empty() {
        return Ok(None);
    }
    if let Some(f) = t.strip_prefix('=') {
        return Expr::parse_vars(f, &["x", "i", "n"])
            .map(|e| Some(MassOp::Formula(e)))
            .map_err(|e| format!("Formula: {e}"));
    }
    let num = |s: &str| -> Result<f64, String> {
        let v: f64 = s
            .trim()
            .parse()
            .map_err(|_| format!("\"{t}\" is not a change: write n, n%, *n, /n, +n, -n or =formula"))?;
        if v.is_finite() { Ok(v) } else { Err(format!("\"{t}\" is not a finite number")) }
    };
    Ok(Some(if let Some(p) = t.strip_suffix('%') {
        MassOp::Percent(num(p)?)
    } else if let Some(r) = t.strip_prefix('*') {
        MassOp::Mul(num(r)?)
    } else if let Some(r) = t.strip_prefix('/') {
        let d = num(r)?;
        if d == 0.0 {
            return Err("Division by zero".into());
        }
        MassOp::Div(d)
    } else if let Some(r) = t.strip_prefix('+') {
        MassOp::Add(num(r)?)
    } else if let Some(r) = t.strip_prefix('-') {
        MassOp::Sub(num(r)?)
    } else {
        MassOp::Set(num(t)?)
    }))
}

impl MassOp {
    /// The new value of `x` (note `i` of `n`), not yet rounded.
    pub fn apply(&self, x: f64, i: usize, n: usize) -> Result<f64, String> {
        Ok(match self {
            MassOp::Set(v) => *v,
            MassOp::Percent(p) => x * p / 100.0,
            MassOp::Mul(m) => x * m,
            MassOp::Div(d) => x / d,
            MassOp::Add(a) => x + a,
            MassOp::Sub(s) => x - s,
            MassOp::Formula(e) => e.eval_vars(&[x, i as f64, n as f64]).map_err(|e| format!("Formula: {e}"))?,
        })
    }
}

/// The five fields of one Mass Change.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MassChange {
    pub velocity: Option<MassOp>,
    pub step: Option<MassOp>,
    pub gate: Option<MassOp>,
    pub note: Option<MassOp>,
    pub tick: Option<MassOp>,
    /// Clip Properties' Transpose and Velocity, applied before the Note and Velocity fields (one edit, one undo step).
    pub transpose: i32,
    pub velocity_set: Option<u8>,
    pub velocity_add: i32,
}

impl MassChange {
    /// Parses the five texts (V, S, G, N, T); the first error names its field.
    pub fn parse(v: &str, s: &str, g: &str, n: &str, t: &str) -> Result<MassChange, String> {
        let f = |field: MassField, text: &str| {
            parse_op(text).map_err(|e| format!("{} ({}): {e}", field.label(), field.letter()))
        };
        Ok(MassChange {
            velocity: f(MassField::Velocity, v)?,
            step: f(MassField::Step, s)?,
            gate: f(MassField::Gate, g)?,
            note: f(MassField::Note, n)?,
            tick: f(MassField::Tick, t)?,
            ..MassChange::default()
        })
    }

    pub fn is_empty(&self) -> bool {
        self.transpose == 0
            && self.velocity_set.is_none()
            && self.velocity_add == 0
            && self.velocity.is_none()
            && self.step.is_none()
            && self.gate.is_none()
            && self.note.is_none()
            && self.tick.is_none()
    }
}

fn round(v: f64) -> f64 {
    v.round()
}

/// Applies `mc` to `records` (any order; the result is in start order, ties
/// keeping their order). `keys` bounds the key range.
pub fn apply(records: &[NoteRecord], mc: &MassChange, keys: KeyRange) -> Result<Vec<NoteRecord>, String> {
    let mut out: Vec<NoteRecord> = records.to_vec();
    out.sort_by_key(|r| r.start_tick);
    let n = out.len();
    let Some(anchor) = out.first().map(|r| r.start_tick) else {
        return Ok(out);
    };
    let range = |what: &str, v: f64| -> Result<u64, String> {
        if v < 0.0 {
            Err(format!("{what} would be negative ({v})"))
        } else if v > 9_007_199_254_740_992.0 {
            Err(format!("{what} would be too large"))
        } else {
            Ok(v as u64)
        }
    };
    if let Some(op) = &mc.tick {
        for (i, r) in out.iter_mut().enumerate() {
            let rel = (r.start_tick - anchor) as f64;
            let v = round(op.apply(rel, i, n)?) + anchor as f64;
            r.start_tick =
                range("A note's start", v).map_err(|e| format!("Tick: {e} (it would start before the song)"))?;
        }
        out.sort_by_key(|r| r.start_tick);
    }
    if let Some(op) = &mc.step {
        let starts: Vec<u64> = out.iter().map(|r| r.start_tick).collect();
        let mut at = starts[0];
        for i in 1..n {
            let gap = (starts[i] - starts[i - 1]) as f64;
            let g = range("A step", round(op.apply(gap, i - 1, n - 1)?)).map_err(|e| format!("Step: {e}"))?;
            at = at.checked_add(g).ok_or("Step: a start would be too large")?;
            out[i].start_tick = at;
        }
    }
    let top = match keys {
        KeyRange::Extended256 => 255.0,
        _ => 127.0,
    };
    for (i, r) in out.iter_mut().enumerate() {
        if let Some(op) = &mc.gate {
            let g = round(op.apply(r.duration_ticks as f64, i, n)?).max(1.0);
            r.duration_ticks = range("A gate", g).map_err(|e| format!("Gate: {e}"))?;
        }
        if mc.note.is_some() || mc.transpose != 0 {
            let base = (f64::from(r.attrs.pitch()) + f64::from(mc.transpose)).clamp(0.0, top);
            let k = match &mc.note {
                Some(op) => round(op.apply(base, i, n)?),
                None => base,
            }
            .clamp(0.0, top) as u8;
            r.attrs = if top > 127.0 { r.attrs.with_pitch_wide(k) } else { r.attrs.with_pitch(k) }
                .map_err(|e| format!("Note number: {e}"))?;
        }
        if mc.velocity.is_some() || mc.velocity_set.is_some() || mc.velocity_add != 0 {
            let base = match mc.velocity_set {
                Some(v) => f64::from(v),
                None => f64::from(r.attrs.velocity()) + f64::from(mc.velocity_add),
            }
            .clamp(1.0, 127.0);
            let v = match &mc.velocity {
                Some(op) => round(op.apply(base, i, n)?),
                None => base,
            }
            .clamp(1.0, 127.0) as u8;
            r.attrs = r.attrs.with_velocity(v).map_err(|e| format!("Velocity: {e}"))?;
        }
    }
    Ok(out)
}

/// The edit for the selected notes of `target` (refused as a whole with the
/// reason, nothing selected or nothing to change).
pub fn prepare_mass_change(
    doc: &PlumDocument, target: impl Into<NoteTarget>, mc: &MassChange, control: EditControl<'_>,
) -> Result<PreparedEdit, EditError> {
    if mc.is_empty() {
        return Err(EditError::Invalid("Enter at least one change.".into()));
    }
    let t = note_view(doc, target)?;
    let count = t.notes.selected_count();
    if count == 0 {
        return Err(EditError::NothingSelected);
    }
    let mut records = try_records(count)?;
    t.notes.for_each_selected(|v| records.push(v.record()));
    control.tick(count as u64)?;
    let records = apply(&records, mc, doc.project().keys).map_err(EditError::Invalid)?;
    Ok(PreparedEdit::ReplaceSelected {
        host: t.host(),
        base_revision: t.notes.revision(),
        records: records.into(),
        shift: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::note::{NoteAttrs, NoteOffKind};

    fn rec(start: u64, dur: u64, key: u8, vel: u8) -> NoteRecord {
        NoteRecord::new(start, dur, NoteAttrs::new(key, vel, 0, 64, NoteOffKind::NoteOff).unwrap())
    }

    fn mc(v: &str, s: &str, g: &str, n: &str, t: &str) -> MassChange {
        MassChange::parse(v, s, g, n, t).unwrap()
    }

    #[test]
    fn the_six_domino_forms_and_a_formula() {
        let r = [rec(0, 100, 60, 100), rec(240, 50, 64, 80), rec(480, 10, 67, 10)];
        let k = KeyRange::Standard;
        let vel = |m: &MassChange| -> Vec<u8> { apply(&r, m, k).unwrap().iter().map(|x| x.attrs.velocity()).collect() };
        assert_eq!(vel(&mc("64", "", "", "", "")), vec![64, 64, 64]);
        assert_eq!(vel(&mc("50%", "", "", "", "")), vec![50, 40, 5]);
        assert_eq!(vel(&mc("*2", "", "", "", "")), vec![127, 127, 20]);
        assert_eq!(vel(&mc("/2", "", "", "", "")), vec![50, 40, 5]);
        assert_eq!(vel(&mc("+30", "", "", "", "")), vec![127, 110, 40]);
        assert_eq!(vel(&mc("-50", "", "", "", "")), vec![50, 30, 1]);
        assert_eq!(vel(&mc("=x - 10*i", "", "", "", "")), vec![100, 70, 1]);
        let keys: Vec<u8> = apply(&r, &mc("", "", "", "+12", ""), k).unwrap().iter().map(|x| x.attrs.pitch()).collect();
        assert_eq!(keys, vec![72, 76, 79]);
        let gates: Vec<u64> =
            apply(&r, &mc("", "", "*0.001", "", ""), k).unwrap().iter().map(|x| x.duration_ticks).collect();
        assert_eq!(gates, vec![1, 1, 1], "a gate stays at least 1 tick");
    }

    #[test]
    fn tick_and_step_keep_the_first_note_and_refuse_before_the_song() {
        let r = [rec(960, 10, 60, 100), rec(1200, 10, 62, 100), rec(1680, 10, 64, 100)];
        let k = KeyRange::Standard;
        let starts = |m: &MassChange| -> Vec<u64> { apply(&r, m, k).unwrap().iter().map(|x| x.start_tick).collect() };
        // Tick ×2 from the first note; +100 shifts; set 0 stacks them.
        assert_eq!(starts(&mc("", "", "", "", "*2")), vec![960, 1440, 2400]);
        assert_eq!(starts(&mc("", "", "", "", "+100")), vec![1060, 1300, 1780]);
        assert_eq!(starts(&mc("", "", "", "", "0")), vec![960, 960, 960]);
        // Step: every gap set to 120, or halved.
        assert_eq!(starts(&mc("", "120", "", "", "")), vec![960, 1080, 1200]);
        assert_eq!(starts(&mc("", "50%", "", "", "")), vec![960, 1080, 1320]);
        // Tick then Step: the step reads the new starts.
        assert_eq!(starts(&mc("", "+10", "", "", "*2")), vec![960, 1450, 2420]);
        let e = apply(&r, &mc("", "", "", "", "-2000"), k).unwrap_err();
        assert!(e.contains("before the song"), "{e}");
        let e = apply(&r, &mc("", "-1000", "", "", ""), k).unwrap_err();
        assert!(e.contains("Step"), "{e}");
    }

    #[test]
    fn parsing_names_the_field_and_the_forms() {
        assert_eq!(parse_op("  ").unwrap(), None);
        assert_eq!(parse_op("12.5%").unwrap(), Some(MassOp::Percent(12.5)));
        assert_eq!(parse_op("-3").unwrap(), Some(MassOp::Sub(3.0)));
        assert!(parse_op("/0").is_err());
        assert!(parse_op("abc").unwrap_err().contains("n%"));
        let e = MassChange::parse("", "", "x", "", "").unwrap_err();
        assert!(e.starts_with("Gate (G)"), "{e}");
        let e = MassChange::parse("=y", "", "", "", "").unwrap_err();
        assert!(e.contains("Formula"), "{e}");
        assert!(MassChange::default().is_empty());
    }

    #[test]
    fn transpose_and_velocity_come_before_the_fields() {
        let r = [rec(0, 10, 60, 100)];
        let mut m = mc("/2", "", "", "*1", "");
        m.transpose = 12;
        m.velocity_add = 20;
        let o = apply(&r, &m, KeyRange::Standard).unwrap();
        assert_eq!((o[0].attrs.pitch(), o[0].attrs.velocity()), (72, 60));
        m.velocity_set = Some(40);
        let o = apply(&r, &m, KeyRange::Standard).unwrap();
        assert_eq!(o[0].attrs.velocity(), 20);
    }

    #[test]
    fn keys_follow_the_key_range() {
        let r = [rec(0, 10, 120, 100)];
        let p = |k| apply(&r, &mc("", "", "", "+100", ""), k).unwrap()[0].attrs.pitch();
        assert_eq!(p(KeyRange::Standard), 127);
        assert_eq!(p(KeyRange::Extended256), 220);
    }
}
