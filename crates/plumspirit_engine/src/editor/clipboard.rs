//! Internal note clipboard.
//!
//! The clipboard owns compact copies of the copied notes (relative start, duration, packed pitch/velocity/channel/off
//! data). It never refers to document memory, so deleting the source notes or the source track does not affect it. The
//! musical clipboard encodes these records without document references.

use super::{EditError, PreparedEdit, try_records};
use crate::model::document::PlumDocument;
use crate::model::note::{NoteAttrs, NoteRecord, SubchannelId};
use crate::model::track::Subchannel;
use std::collections::HashSet;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Clipboard {
    /// Notes with `start_tick` relative to the earliest copied note, in stored order.
    pub(super) records: Vec<NoteRecord>,
    /// The subchannels the copied notes use (so a paste into another track can recreate the ones it lacks).
    pub(super) subs: Vec<Subchannel>,
    /// The groups the copied notes use, with their ancestors (v0.7): a paste
    /// creates fresh groups with the same names, colours and nesting.
    pub(super) groups: Vec<crate::model::GroupInfo>,
}

impl Clipboard {
    /// Copies the selected notes of `track`. Returns `Ok(None)` if nothing is
    /// selected. Fails gracefully if the copy cannot be allocated.
    pub fn copy_selected<'a>(track: impl Into<super::HostView<'a>>) -> Result<Option<Clipboard>, EditError> {
        let track = track.into();
        let Some(b) = track.notes.selection_bounds() else {
            return Ok(None);
        };
        let mut records = try_records(b.count)?;
        records.resize(b.count, NoteRecord::new(0, 0, NoteAttrs::default()));
        let moved = |_: &mut (), mut r: NoteRecord| {
            r.start_tick -= b.min_start;
            r
        };
        track.notes.map_into(false, &mut records, moved, |_, _| {});
        let mut used = super::used_subchannels(&records);
        used.sort_unstable_by_key(|(id, _)| *id);
        let subs = used
            .into_iter()
            .map(|(id, channel)| track.subchannels().get(id).cloned().unwrap_or_else(|| Subchannel::new(id, channel)))
            .collect();
        Ok(Some(Clipboard { records, subs, groups: Vec::new() }))
    }

    /// v1.0-beta2 B2-F18: one clipboard from the copies of several note hosts (the clips of a Track Aggregate), each
    /// moved `offset` ticks after the earliest copied note of all; notes ordered by start (stable), subchannels and
    /// groups each once (the first wins).
    pub fn combine(parts: Vec<(Clipboard, u64)>) -> Clipboard {
        let mut out = Clipboard::default();
        for (c, offset) in parts {
            out.records.extend(c.records.into_iter().map(|mut r| {
                r.start_tick = r.start_tick.saturating_add(offset);
                r
            }));
            for s in c.subs {
                if !out.subs.iter().any(|x| x.id == s.id) {
                    out.subs.push(s);
                }
            }
            for g in c.groups {
                if !out.groups.iter().any(|x| x.id == g.id) {
                    out.groups.push(g);
                }
            }
        }
        out.records.sort_by_key(|r| r.start_tick);
        out.subs.sort_by_key(|s| s.id);
        out.groups.sort_by_key(|g| g.id);
        out
    }

    /// Like [`Clipboard::copy_selected`], also remembering the copied notes' groups (and their ancestors) from `table`.
    pub fn copy_selected_with_groups<'a>(
        track: impl Into<super::HostView<'a>>, table: &crate::model::GroupTable,
    ) -> Result<Option<Clipboard>, EditError> {
        let Some(mut c) = Self::copy_selected(track)? else {
            return Ok(None);
        };
        let mut ids: Vec<u32> =
            super::first_of_each(&c.records, |r| r.group).iter().map(|r| r.group).filter(|&g| g != 0).collect();
        let mut seen: HashSet<u32> = ids.iter().copied().collect();
        let mut i = 0;
        while i < ids.len() {
            if let Some(g) = table.get(ids[i])
                && g.parent != 0
                && seen.insert(g.parent)
            {
                ids.push(g.parent);
            }
            i += 1;
        }
        ids.sort_unstable();
        c.groups = ids.iter().filter_map(|&id| table.get(id).cloned()).collect();
        Ok(Some(c))
    }

    /// V11-MIC-01: a clipboard of `records` (start ticks relative to the
    /// earliest; subchannel ids kept, resolved against the destination).
    pub fn from_records(records: Vec<NoteRecord>) -> Clipboard {
        Clipboard { records, ..Clipboard::default() }
    }

    /// v1.4: a clipboard of foreign `records` (Spiderweb Notes, Domino's copy, Spiderweb share codes) whose notes name
    /// only a MIDI channel: one Subchannel per channel used (its id = the channel), every note on its channel's, so a
    /// paste maps them onto the destination's Subchannels (or adds the ones it lacks) instead of refusing an unknown
    /// Subchannel.
    pub fn from_channel_records(mut records: Vec<NoteRecord>) -> Clipboard {
        let mut chans = std::collections::BTreeSet::new();
        for r in &mut records {
            let ch = r.attrs.channel();
            chans.insert(ch);
            r.sub = crate::model::SubchannelId(u32::from(ch));
        }
        Clipboard {
            records,
            subs: chans.into_iter().map(|ch| Subchannel::new(crate::model::SubchannelId(u32::from(ch)), ch)).collect(),
            ..Clipboard::default()
        }
    }

    /// Whether the copied notes belong to groups.
    pub fn has_groups(&self) -> bool {
        has_groups(&self.records)
    }

    /// [`Clipboard::prepare_paste`] for notes in groups: the pasted notes go to fresh groups (same names, colours,
    /// nesting and links; unlocked), returned as the new group table to commit in the same undo step.
    pub fn prepare_paste_grouped(
        &self, doc: &PlumDocument, track_index: impl Into<super::NoteTarget>, at_tick: u64,
    ) -> Result<(PreparedEdit, crate::model::GroupTable), EditError> {
        self.try_clone()?.into_paste_grouped(doc, track_index, at_tick)
    }

    /// [`Clipboard::prepare_paste_grouped`] that moves the notes into the edit.
    pub fn into_paste_grouped(
        mut self, doc: &PlumDocument, track_index: impl Into<super::NoteTarget>, at_tick: u64,
    ) -> Result<(PreparedEdit, crate::model::GroupTable), EditError> {
        let groups = std::mem::take(&mut self.groups);
        let edit = self.into_paste(doc, track_index, at_tick)?;
        let (table, ids) =
            super::interchange::import_groups(&doc.project().groups, &groups).map_err(EditError::Invalid)?;
        let edit = match edit {
            PreparedEdit::InsertSelected { host, base_revision, mut records, subs_track, new_subs } => {
                let of = |group: u32| ids.get(&group).copied().unwrap_or(0);
                if !groups.is_empty() || has_groups(&records) {
                    let list: &mut Vec<NoteRecord> = std::sync::Arc::make_mut(&mut records);
                    each_part(list, |part| {
                        let mut last = (0, of(0));
                        for r in part {
                            if r.group != last.0 {
                                last = (r.group, of(r.group));
                            }
                            r.group = last.1;
                        }
                        true
                    });
                }
                PreparedEdit::InsertSelected { host, base_revision, records, subs_track, new_subs }
            }
            other => other,
        };
        Ok((edit, table))
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// Ticks from the first copied note's start to the latest end.
    pub fn span(&self) -> u64 {
        self.records.iter().map(|r| r.start_tick.saturating_add(r.duration_ticks)).max().unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    pub fn records(&self) -> &[NoteRecord] {
        &self.records
    }

    pub fn heap_bytes(&self) -> usize {
        self.records.capacity() * std::mem::size_of::<NoteRecord>()
    }

    /// Prepares pasting into track `track_index` so the earliest copied note starts at `at_tick`. Relative timing,
    /// pitch, duration, channel and velocities are preserved; the pasted notes become the selection.
    ///
    /// Subchannels: every note keeps its subchannel number. When the destination has no subchannel with that number,
    /// the paste creates it (same name and MIDI channel as in the source) as part of the same undo step; pasting again
    /// reuses it, so repeated pastes never multiply subchannels.
    pub fn prepare_paste(
        &self, doc: &PlumDocument, track_index: impl Into<super::NoteTarget>, at_tick: u64,
    ) -> Result<PreparedEdit, EditError> {
        self.try_clone()?.into_paste(doc, track_index, at_tick)
    }

    fn try_clone(&self) -> Result<Clipboard, EditError> {
        let mut records = try_records(self.records.len())?;
        records.extend_from_slice(&self.records);
        Ok(Clipboard { records, subs: self.subs.clone(), groups: self.groups.clone() })
    }

    /// [`Clipboard::prepare_paste`] that moves the notes into the edit instead of copying them.
    pub fn into_paste(
        self, doc: &PlumDocument, track_index: impl Into<super::NoteTarget>, at_tick: u64,
    ) -> Result<PreparedEdit, EditError> {
        if self.records.is_empty() {
            return Err(EditError::ClipboardEmpty);
        }
        let t = super::note_view(doc, track_index)?;
        // Notes copied in a 256-key project paste only where their keys exist.
        let top = doc.project().keys.max_pitch();
        let parts = super::in_parts(&self.records, |_, part| {
            part.iter().fold((u8::MAX, 0u8), |(lo, hi), r| (lo.min(r.attrs.pitch()), hi.max(r.attrs.pitch())))
        });
        let (lo, hi) = parts.into_iter().fold((u8::MAX, 0), |a, b| (a.0.min(b.0), a.1.max(b.1)));
        if hi > top {
            return Err(EditError::PitchOutOfRange {
                operation: "Pasting here",
                lowest: i32::from(lo),
                highest: i32::from(hi),
                top,
            });
        }
        let overflow = EditError::TickOverflow { operation: "Pasting here" };
        let new_subs: Vec<Subchannel> = self.subs.into_iter().filter(|sc| !t.subchannels().contains(sc.id)).collect();
        let main = t.subchannels().first().id;
        // Notes copied from a subchannel that no longer existed at copy time (or
        // a clipboard from before subchannels) fall back to the main one.
        let known: HashSet<SubchannelId> = t.subchannels().entries().iter().chain(&new_subs).map(|s| s.id).collect();
        let mut out = self.records;
        let all_known = super::used_subchannels(&out).iter().all(|(id, _)| known.contains(id));
        let fits = each_part(&mut out, |part| {
            let mut fits = true;
            for r in part {
                let start = at_tick.checked_add(r.start_tick);
                fits &= start.is_some_and(|s| s.checked_add(r.duration_ticks).is_some());
                r.start_tick = start.unwrap_or(u64::MAX);
                if !all_known && !known.contains(&r.sub) {
                    r.sub = main;
                }
            }
            fits
        });
        if !fits {
            return Err(overflow);
        }
        Ok(PreparedEdit::InsertSelected {
            host: t.host(),
            base_revision: t.notes.revision(),
            records: std::sync::Arc::new(out),
            subs_track: t.track.id(),
            new_subs,
        })
    }
}

/// `f` on every part of `records`, on several threads; whether it was true for all of them.
fn each_part(records: &mut [NoteRecord], f: impl Fn(&mut [NoteRecord]) -> bool + Sync) -> bool {
    const PART: usize = 1 << 16;
    let threads = crate::par::threads(records.len());
    let all = std::sync::atomic::AtomicBool::new(true);
    crate::par::each(records.chunks_mut(PART), threads, |part| {
        all.fetch_and(f(part), std::sync::atomic::Ordering::Relaxed);
    });
    all.into_inner()
}

fn has_groups(records: &[NoteRecord]) -> bool {
    super::in_parts(records, |_, part| part.iter().any(|r| r.group != 0)).into_iter().any(|any| any)
}

#[cfg(test)]
mod combine_tests {
    use super::*;

    /// B2-F18: copies of two clips become one clipboard in song order.
    #[test]
    fn combined_copies_keep_their_distance() {
        use crate::model::note::{NoteAttrs, NoteOffKind};
        let a = NoteAttrs::new(60, 100, 0, 0, NoteOffKind::NoteOff).unwrap();
        let one = |t: u64| Clipboard { records: vec![NoteRecord::new(t, 10, a)], ..Clipboard::default() };
        let c = Clipboard::combine(vec![(one(0), 500), (one(5), 0)]);
        let starts: Vec<u64> = c.records().iter().map(|r| r.start_tick).collect();
        assert_eq!(starts, vec![5, 500]);
    }
}
