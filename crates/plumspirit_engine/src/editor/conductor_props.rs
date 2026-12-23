//! Conductor Properties (v1.1 V11-CON-01, DOCX p.2: "its conductor track should have Conductor Properties which
//! controls the general stuff"; D12: only global timing and markers). One planner for the window: the start tempo and
//! time signature, a tempo change at a position, every tempo scaled by a percentage, and marker renames, deletions and
//! one new marker — as one undo step.
//!
//! The Conductor validates each change against the revision it was prepared from, so the changes are prepared one after
//! another on a working copy (each against the state the previous one leaves) and applied in the same order as one
//! group: nothing changes unless all of them can.

use crate::history::Operation;
use crate::model::conductor::{Conductor, ConductorEdit, ConductorError};
use crate::model::{Bpm, TempoValue};

/// What Conductor Properties changes (every field `None` / empty: keep).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConductorProps {
    /// The tempo at the song's start.
    pub start_tempo: Option<Bpm>,
    /// The time signature at the song's start: (numerator, denominator as a power of two).
    pub start_signature: Option<(u8, u8)>,
    /// A tempo change at a tick (edits the one already there).
    pub tempo_at: Option<(u64, Bpm)>,
    /// Every tempo multiplied by this percentage (1 – 1,000; 100 keeps).
    pub tempo_percent: Option<u32>,
    /// Marker id → new title (`None`: delete the marker).
    pub markers: Vec<(u32, Option<String>)>,
    /// A new point marker (tick, title).
    pub add_marker: Option<(u64, String)>,
}

impl ConductorProps {
    pub fn is_empty(&self) -> bool {
        *self == ConductorProps::default()
    }
}

/// `v` scaled by `percent` (exact for a BPM; a MIDI tempo rounds to the nearest microsecond, kept in 1 – 16,777,215).
pub fn scale_tempo(v: TempoValue, percent: u32) -> Result<TempoValue, ConductorError> {
    match v {
        TempoValue::Bpm(b) => {
            let m = b.mantissa().checked_mul(u64::from(percent)).ok_or(ConductorError::InvalidTempo)?;
            Bpm::new(m, b.exponent() - 2).map(TempoValue::Bpm).map_err(|_| ConductorError::InvalidTempo)
        }
        TempoValue::Micros(us) => {
            let p = u64::from(percent.max(1));
            let scaled = (u64::from(us) * 100 + p / 2) / p;
            Ok(TempoValue::Micros(scaled.clamp(1, u64::from(crate::model::project::MAX_MIDI_TEMPO_MICROS)) as u32))
        }
    }
}

/// The undo step for `props` on `conductor` (`Ok(None)`: nothing changes).
pub fn plan(conductor: &Conductor, props: &ConductorProps) -> Result<Option<Operation>, ConductorError> {
    if props.tempo_percent.is_some_and(|p| p == 0 || p > 1000) {
        return Err(ConductorError::InvalidTempo);
    }
    let mut work = conductor.clone();
    let mut ops: Vec<Operation> = Vec::new();
    let mut step = |work: &mut Conductor, edit: ConductorEdit, label: &'static str| {
        if edit.is_empty() {
            return Ok::<(), ConductorError>(());
        }
        work.apply(&edit)?;
        ops.push(Operation::Conductor { edit, label });
        Ok(())
    };
    if let Some(p) = props.tempo_percent.filter(|&p| p != 100) {
        let points: Vec<_> = work.tempo_points().to_vec();
        for t in points {
            let v = scale_tempo(t.value, p)?;
            let e = work.prepare_set_tempo(Some(t.id), t.tick, v, t.interp)?;
            step(&mut work, e, "Scale Tempo")?;
        }
    }
    if let Some(b) = props.start_tempo {
        let e = work.prepare_set_start_tempo(TempoValue::Bpm(b))?;
        step(&mut work, e, "Set Tempo")?;
    }
    if let Some((tick, b)) = props.tempo_at {
        let interp = work.tempo_points()[work.tempo_index_at(tick)].interp;
        let e = work.prepare_set_tempo(None, tick, TempoValue::Bpm(b), interp)?;
        step(&mut work, e, "Set Tempo")?;
    }
    if let Some((num, pow)) = props.start_signature {
        let id = work.time_signatures().first().map(|s| s.id);
        let e = work.prepare_set_signature(id, 0, num, pow)?;
        step(&mut work, e, "Set Time Signature")?;
    }
    let mut deleted: Vec<u32> = Vec::new();
    for (id, title) in &props.markers {
        match title {
            None => deleted.push(*id),
            Some(t) => {
                let (_, m) = work.marker_by_id(*id).ok_or(ConductorError::NoSuchEntry)?;
                let (start, end) = (m.start, m.end);
                let e = work.prepare_set_marker(Some(*id), start, end, t)?;
                step(&mut work, e, "Edit Marker")?;
            }
        }
    }
    if !deleted.is_empty() {
        let e = work.prepare_remove_markers(&deleted)?;
        step(&mut work, e, "Delete Markers")?;
    }
    if let Some((tick, title)) = &props.add_marker {
        let e = work.prepare_set_marker(None, *tick, None, title)?;
        step(&mut work, e, "Add Marker")?;
    }
    Ok(match ops.len() {
        0 => None,
        _ => Some(Operation::Group { ops, label: "Conductor Properties" }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::{History, HistoryLimits};
    use crate::model::PlumDocument;

    fn bpm(s: &str) -> Bpm {
        Bpm::parse(s).unwrap()
    }

    #[test]
    fn one_step_sets_start_tempo_meter_markers_and_scales_every_tempo() {
        let mut d = PlumDocument::new_project("c".into(), Bpm::DEFAULT, 960);
        let mut h = History::new(HistoryLimits::default());
        // A tempo change at bar 3 and two markers.
        let c = d.conductor();
        let e = c.prepare_set_tempo(None, 7_680, TempoValue::Bpm(bpm("150")), c.tempo_points()[0].interp).unwrap();
        h.apply(&mut d, Operation::Conductor { edit: e, label: "t" }).unwrap();
        let e = d.conductor().prepare_set_marker(None, 0, None, "Intro").unwrap();
        h.apply(&mut d, Operation::Conductor { edit: e, label: "m" }).unwrap();
        let e = d.conductor().prepare_set_marker(None, 3_840, None, "Verse").unwrap();
        h.apply(&mut d, Operation::Conductor { edit: e, label: "m" }).unwrap();
        let before = d.conductor().clone();
        let ids: Vec<u32> = d.conductor().markers().iter().map(|m| m.id).collect();
        let props = ConductorProps {
            start_signature: Some((3, 2)),
            tempo_percent: Some(50),
            markers: vec![(ids[0], Some("Opening".into())), (ids[1], None)],
            add_marker: Some((11_520, "Drop".into())),
            ..Default::default()
        };
        let op = plan(d.conductor(), &props).unwrap().unwrap();
        h.apply(&mut d, op).unwrap();
        let c = d.conductor();
        let bpms: Vec<f64> = c.tempo_points().iter().map(|p| p.bpm_f64()).collect();
        assert_eq!(bpms, vec![60.0, 75.0]);
        assert_eq!(c.signature_at(0).numerator, 3);
        assert_eq!(c.signature_at(0).denominator(), 4);
        let titles: Vec<String> =
            c.markers().iter().map(|m| String::from_utf8_lossy(m.title_bytes()).into_owned()).collect();
        assert_eq!(titles, vec!["Opening".to_string(), "Drop".to_string()]);
        assert_eq!(h.undo_label(), Some("Conductor Properties"));
        h.undo(&mut d).unwrap();
        assert!(d.conductor().same_content(&before));
        // Nothing to change; a refused value changes nothing.
        assert!(plan(d.conductor(), &ConductorProps::default()).unwrap().is_none());
        assert!(plan(d.conductor(), &ConductorProps { tempo_percent: Some(0), ..Default::default() }).is_err());
        let bad =
            ConductorProps { start_tempo: Some(bpm("90")), add_marker: Some((0, "   ".into())), ..Default::default() };
        assert!(plan(d.conductor(), &bad).is_err());
        assert!(d.conductor().same_content(&before));
    }

    #[test]
    fn scaling_a_midi_tempo_rounds_to_the_microsecond_and_stays_in_range() {
        assert_eq!(scale_tempo(TempoValue::Micros(500_000), 200).unwrap(), TempoValue::Micros(250_000));
        assert_eq!(scale_tempo(TempoValue::Micros(500_000), 300).unwrap(), TempoValue::Micros(166_667));
        assert_eq!(scale_tempo(TempoValue::Micros(16_000_000), 1).unwrap(), TempoValue::Micros(16_777_215));
        assert_eq!(scale_tempo(TempoValue::Bpm(bpm("123.45")), 10).unwrap(), TempoValue::Bpm(bpm("12.345")));
    }
}
