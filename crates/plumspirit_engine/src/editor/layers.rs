//! v1.1 V11-MIC-01 — Microtracks: manual layers inside one musical track
//! (contract §007A/C/D). See `docs/v1_1/MICROTRACKS.md`.
//!
//! A track's **Default layer** is its own notes (its primary placement). Every further layer is an owned content shown
//! at the identity on the same track — start 0, offset 0, open length, never looping — flagged as a layer
//! ([`crate::model::LayerFlags`]: visible, locked, order). Because a layer is placed exactly like the track's own
//! notes, playback, export, analysis and the Track Aggregate treat it as part of the track with no new code path, and
//! MIDI export flattens it without losing a channel, start, gate, velocity, Note Off or event order. A note belongs to
//! exactly one layer: the store it is in. Nothing is per note; a track without layers is exactly what it was (no
//! record, no format change).
//!
//! Every function here plans one undoable [`Operation`] (a clip layout change,
//! or a group of note edits and a layout change) — nothing is applied.

use super::NoteTarget;
use super::clipboard::Clipboard;
use super::clips::{
    ClipEditError, copy_content, new_clip_id, new_content_id, placement, put, set_clips, take, track_id,
};
use crate::history::Operation;
use crate::model::{ClipId, ClipPlacement, ContentRef, LayerFlags, OwnedContent, PlumDocument, TrackId};

type Planned = Result<Operation, ClipEditError>;

fn err<T>(m: &str) -> Result<T, ClipEditError> {
    Err(ClipEditError(m.into()))
}

/// The most layers one track may have (a guard against runaway scripts, not
/// a design limit: each layer is one small record and one store).
pub const MAX_LAYERS_PER_TRACK: usize = 4_096;

/// One layer of a track as the Layers panel lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layer {
    pub clip: ClipId,
    pub content: ContentRef,
    pub name: String,
    pub flags: LayerFlags,
    /// Notes in the layer.
    pub notes: usize,
    /// The track's own notes (cannot be deleted or reordered).
    pub default: bool,
}

impl Layer {
    /// The note target that edits this layer (on track `host`).
    pub fn target(&self, host: usize) -> NoteTarget {
        match self.content {
            ContentRef::Track(_) => NoteTarget::Track(host),
            ContentRef::Owned(c) => NoteTarget::Content { host, content: c },
        }
    }
}

fn primary(doc: &PlumDocument, t: TrackId) -> ClipPlacement {
    doc.clips().placement(ClipId::Primary(t)).unwrap_or_else(|| ClipPlacement::primary(t))
}

/// The layers of track `track`: the Default layer first, then the others by
/// order (ties by id). A track without layers lists only the Default layer.
pub fn layers_of(doc: &PlumDocument, track: usize) -> Vec<Layer> {
    let Some(t) = doc.track(track) else {
        return Vec::new();
    };
    let id = t.id();
    let p = primary(doc, id);
    let mut out = vec![Layer {
        clip: p.id,
        content: ContentRef::Track(id),
        name: p.name.clone().unwrap_or_else(|| "Default".into()),
        flags: p.layer.unwrap_or_default(),
        notes: t.notes.len(),
        default: true,
    }];
    let mut rest: Vec<ClipPlacement> =
        doc.clips().explicit_placements().iter().filter(|q| q.track == id && q.is_layer()).cloned().collect();
    rest.sort_by_key(|q| (q.layer.map_or(0, |f| f.order), q.id));
    for (i, q) in rest.into_iter().enumerate() {
        out.push(Layer {
            clip: q.id,
            content: q.content,
            name: q.name.clone().unwrap_or_else(|| format!("Layer {}", i + 1)),
            flags: q.layer.unwrap_or_default(),
            notes: doc.notes_of(q.content).map_or(0, |n| n.len()),
            default: false,
        });
    }
    out
}

/// Whether track `track` has layers besides its Default layer.
pub fn has_layers(doc: &PlumDocument, track: usize) -> bool {
    let Some(t) = doc.track(track) else {
        return false;
    };
    let id = t.id();
    doc.clips().explicit_placements().iter().any(|q| q.track == id && q.is_layer())
}

/// The layer placement `clip` if it is a layer (or a Default layer).
fn layer_placement(doc: &PlumDocument, clip: ClipId) -> Result<ClipPlacement, ClipEditError> {
    let p = placement(doc, clip)?;
    if !(p.is_layer() || matches!(p.id, ClipId::Primary(_))) {
        return err("That is not a layer.");
    }
    Ok(p)
}

/// New Layer: an empty layer on track `track`, after its last layer, named `name` (or "Layer N").
pub fn add_layer(doc: &PlumDocument, track: usize, name: Option<&str>) -> Planned {
    let host = track_id(doc, track)?;
    let have = layers_of(doc, track);
    if have.len() > MAX_LAYERS_PER_TRACK {
        return err("This track has as many layers as it can hold.");
    }
    let order = have.iter().filter(|l| !l.default).map(|l| l.flags.order).max().map_or(1, |o| o.saturating_add(1));
    let mut layout = doc.clips().layout();
    let content = new_content_id(&mut layout)?;
    let id = new_clip_id(&mut layout)?;
    let name = name
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(String::from)
        .unwrap_or_else(|| format!("Layer {}", have.len()));
    put(
        &mut layout,
        ClipPlacement {
            id,
            track: host,
            content: ContentRef::Owned(content),
            start: 0,
            offset: 0,
            length: None,
            muted: false,
            name: Some(name),
            color: None,
            looping: None,
            layer: Some(LayerFlags { order, ..LayerFlags::default() }),
            revision: 0,
        },
    );
    Ok(set_clips(layout, vec![OwnedContent::new(content)], "New Layer"))
}

/// Shows / hides or locks / unlocks layer `clip` (the Default layer too).
pub fn set_layer_flags(doc: &PlumDocument, clip: ClipId, visible: bool, locked: bool) -> Planned {
    let mut p = layer_placement(doc, clip)?;
    let mut f = p.layer.unwrap_or_default();
    let label = if f.visible != visible {
        if visible { "Show Layer" } else { "Hide Layer" }
    } else if locked {
        "Lock Layer"
    } else {
        "Unlock Layer"
    };
    f.visible = visible;
    f.locked = locked;
    // The Default layer at its defaults is stored implicitly again.
    p.layer = (p.is_layer() || f != LayerFlags::default()).then_some(f);
    let mut layout = doc.clips().layout();
    put(&mut layout, p);
    Ok(set_clips(layout, Vec::new(), label))
}

/// Renames layer `clip` (an empty name: the default name).
pub fn rename_layer(doc: &PlumDocument, clip: ClipId, name: &str) -> Planned {
    let mut p = layer_placement(doc, clip)?;
    let n = name.trim();
    p.name = (!n.is_empty()).then(|| n.to_string());
    let mut layout = doc.clips().layout();
    put(&mut layout, p);
    Ok(set_clips(layout, Vec::new(), "Rename Layer"))
}

/// Moves layer `clip` one place up (`up`) or down among the track's layers (the Default layer stays first).
pub fn move_layer(doc: &PlumDocument, track: usize, clip: ClipId, up: bool) -> Planned {
    let layers: Vec<Layer> = layers_of(doc, track).into_iter().filter(|l| !l.default).collect();
    let Some(i) = layers.iter().position(|l| l.clip == clip) else {
        return err("That is not a layer of this track.");
    };
    let j = if up { i.checked_sub(1) } else { Some(i + 1) };
    let Some(j) = j.filter(|&j| j < layers.len()) else {
        return err("The layer is already at that end.");
    };
    // Renumber the layers in their new order (orders stay distinct).
    let mut order: Vec<ClipId> = layers.iter().map(|l| l.clip).collect();
    order.swap(i, j);
    let mut layout = doc.clips().layout();
    for (k, id) in order.into_iter().enumerate() {
        let mut p = placement(doc, id)?;
        if let Some(f) = p.layer.as_mut() {
            f.order = k as u32 + 1;
        }
        put(&mut layout, p);
    }
    Ok(set_clips(layout, Vec::new(), "Reorder Layers"))
}

/// Duplicate Layer: a new layer with a copy of `clip`'s notes and channel events, after the last layer.
pub fn duplicate_layer(doc: &PlumDocument, track: usize, clip: ClipId) -> Planned {
    let src = layer_placement(doc, clip)?;
    let host = track_id(doc, track)?;
    if src.track != host {
        return err("That is not a layer of this track.");
    }
    let have = layers_of(doc, track);
    let order = have.iter().filter(|l| !l.default).map(|l| l.flags.order).max().map_or(1, |o| o.saturating_add(1));
    let name = have.iter().find(|l| l.clip == clip).map_or_else(|| "Layer".into(), |l| format!("{} Copy", l.name));
    let mut layout = doc.clips().layout();
    let content = new_content_id(&mut layout)?;
    let id = new_clip_id(&mut layout)?;
    let mut copy = copy_content(doc, src.content, content)?;
    // Track content copies keep the track's name: a layer is named by its placement only.
    copy.name = None;
    copy.color = None;
    put(
        &mut layout,
        ClipPlacement {
            id,
            track: host,
            content: ContentRef::Owned(content),
            start: 0,
            offset: 0,
            length: None,
            muted: false,
            name: Some(name),
            color: None,
            looping: None,
            layer: Some(LayerFlags { order, ..src.layer.unwrap_or_default() }),
            revision: 0,
        },
    );
    Ok(set_clips(layout, vec![copy], "Duplicate Layer"))
}

/// Delete Layer `clip`. `keep_notes`: its notes move to the Default layer first (one undo step); otherwise they are
/// deleted with it (the undo record keeps them). The Default layer cannot be deleted.
pub fn delete_layer(doc: &PlumDocument, track: usize, clip: ClipId, keep_notes: bool) -> Planned {
    let p = layer_placement(doc, clip)?;
    if !p.is_layer() {
        return err("The Default layer cannot be deleted.");
    }
    let host = track_id(doc, track)?;
    if p.track != host {
        return err("That is not a layer of this track.");
    }
    let mut layout = doc.clips().layout();
    take(&mut layout, clip);
    let remove = set_clips(layout, Vec::new(), "Delete Layer");
    let has_notes = doc.notes_of(p.content).is_some_and(|n| !n.is_empty());
    if !keep_notes || !has_notes {
        return Ok(remove);
    }
    let ContentRef::Owned(c) = p.content else {
        return err("That is not a layer.");
    };
    let _ = c;
    let notes = doc.notes_of(p.content).ok_or_else(|| ClipEditError("That layer no longer exists.".into()))?;
    let records: Vec<crate::model::NoteRecord> = notes.iter().map(|v| v.record()).collect();
    let insert = insert_records(doc, NoteTarget::Track(track), records)?;
    Ok(Operation::Group { ops: vec![insert, remove], label: "Delete Layer (Keep Notes)" })
}

/// Inserts `records` (song ticks = content ticks: layers sit at the identity) into `to`, selected.
fn insert_records(doc: &PlumDocument, to: NoteTarget, records: Vec<crate::model::NoteRecord>) -> Planned {
    let Some(min) = records.iter().map(|r| r.start_tick).min() else {
        return err("There are no notes to move.");
    };
    let rel: Vec<crate::model::NoteRecord> = records
        .into_iter()
        .map(|mut r| {
            r.start_tick -= min;
            r
        })
        .collect();
    let clip = Clipboard::from_records(rel);
    let edit = clip.prepare_paste(doc, to, min).map_err(|e| ClipEditError(e.to_string()))?;
    Ok(Operation::Prepared { edit, label: "Move Notes to Layer" })
}

/// Move Selected Notes to Layer: the selected notes of every layer in `from` (other than the destination) move to layer
/// `to` of track `track` at the same ticks, keys, channels, velocities and gates — one undo step. Layers are at the
/// identity, so a note's song tick is unchanged.
pub fn move_selected_to_layer(doc: &PlumDocument, track: usize, from: &[NoteTarget], to: ClipId) -> Planned {
    let layers = layers_of(doc, track);
    let Some(dest) = layers.iter().find(|l| l.clip == to) else {
        return err("That is not a layer of this track.");
    };
    if dest.flags.locked {
        return err("That layer is locked: unlock it to move notes into it.");
    }
    let dest_target = dest.target(track);
    let mut records = Vec::new();
    let mut deletes = Vec::new();
    for &t in from {
        if t == dest_target {
            continue;
        }
        // Only layers of this track (all at the identity).
        if !layers.iter().any(|l| l.target(track) == t) {
            continue;
        }
        let v = super::note_view(doc, t).map_err(|e| ClipEditError(e.to_string()))?;
        if v.notes.selected_count() == 0 {
            continue;
        }
        v.notes.for_each_selected(|n| records.push(n.record()));
        deletes.push(Operation::DeleteSelected { track: t });
    }
    if records.is_empty() {
        return err("Select notes in another layer of this track first.");
    }
    records.sort_by_key(|r| r.start_tick);
    let insert = insert_records(doc, dest_target, records)?;
    let mut ops = deletes;
    ops.push(insert);
    Ok(Operation::Group { ops, label: "Move Notes to Layer" })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::History;
    use crate::model::{Bpm, NoteAttrs, NoteOffKind, NoteRecord};

    fn note(t: u64, d: u64, p: u8, v: u8, c: u8) -> NoteRecord {
        NoteRecord::new(t, d, NoteAttrs::new(p, v, c, 0, NoteOffKind::NoteOff).unwrap())
    }

    fn song() -> PlumDocument {
        let mut d = PlumDocument::new_project("layers".into(), Bpm::DEFAULT, 480);
        let v: Vec<NoteRecord> =
            (0..8u64).map(|i| note(i * 240, 480, 60 + i as u8, 50 + i as u8 * 9, (i % 3) as u8)).collect();
        d.track_mut(0).unwrap().notes.insert_sorted_batch(&v, false).unwrap();
        d
    }

    fn apply(d: &mut PlumDocument, h: &mut History, op: Operation) {
        h.apply(d, op).unwrap();
    }

    fn all_notes(d: &PlumDocument) -> Vec<(u64, u64, u8, u8, u8)> {
        let mut v: Vec<_> = d
            .placed_contents(0)
            .iter()
            .flat_map(|pc| {
                pc.notes
                    .iter()
                    .map(|n| (n.start_tick, n.duration_ticks, n.attrs.pitch(), n.attrs.velocity(), n.attrs.channel()))
                    .collect::<Vec<_>>()
            })
            .collect();
        v.sort();
        v
    }

    #[test]
    fn layers_add_rename_flag_reorder_duplicate_and_undo() {
        let mut d = song();
        let mut h = History::default();
        assert_eq!(layers_of(&d, 0).len(), 1, "a legacy track: the Default layer only");
        assert!(!has_layers(&d, 0));
        let op = add_layer(&d, 0, None).unwrap();
        apply(&mut d, &mut h, op);
        let op = add_layer(&d, 0, Some("Art")).unwrap();
        apply(&mut d, &mut h, op);
        let l = layers_of(&d, 0);
        let names: Vec<&str> = l.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["Default", "Layer 1", "Art"]);
        assert!(has_layers(&d, 0));
        d.clips().validate(|_| true).unwrap();
        let op = rename_layer(&d, l[1].clip, "  Shading ").unwrap();
        apply(&mut d, &mut h, op);
        let op = set_layer_flags(&d, l[2].clip, false, true).unwrap();
        apply(&mut d, &mut h, op);
        let op = move_layer(&d, 0, l[2].clip, true).unwrap();
        apply(&mut d, &mut h, op);
        let l2 = layers_of(&d, 0);
        let names: Vec<(&str, bool, bool)> =
            l2.iter().map(|l| (l.name.as_str(), l.flags.visible, l.flags.locked)).collect();
        assert_eq!(names, [("Default", true, false), ("Art", false, true), ("Shading", true, false)]);
        assert!(move_layer(&d, 0, l2[1].clip, true).is_err(), "already first");
        // The Default layer's flags are stored on its primary, then implicit again at the defaults.
        let op = set_layer_flags(&d, l2[0].clip, false, false).unwrap();
        apply(&mut d, &mut h, op);
        assert!(!layers_of(&d, 0)[0].flags.visible);
        let op = set_layer_flags(&d, l2[0].clip, true, false).unwrap();
        apply(&mut d, &mut h, op);
        assert!(d.clips().placement(l2[0].clip).unwrap().layer.is_none());
        let op = duplicate_layer(&d, 0, l2[0].clip).unwrap();
        apply(&mut d, &mut h, op);
        let l3 = layers_of(&d, 0);
        assert_eq!(l3.len(), 4);
        assert_eq!(l3[3].name, "Default Copy");
        assert_eq!(l3[3].notes, 8);
        // Undo everything: the track is a legacy track again.
        while h.can_undo() {
            h.undo(&mut d).unwrap();
        }
        assert_eq!(layers_of(&d, 0).len(), 1);
        assert!(d.clips().is_empty());
    }

    /// Moving notes into and out of layers keeps every note exactly; the flattened notes (what playback and export
    /// read) never change; delete with or without the notes; undo restores.
    #[test]
    fn moving_notes_across_layers_keeps_the_flat_notes() {
        let mut d = song();
        let mut h = History::default();
        let flat = all_notes(&d);
        let op = add_layer(&d, 0, Some("A")).unwrap();
        apply(&mut d, &mut h, op);
        let a = layers_of(&d, 0)[1].clone();
        // Select notes 2..5 of the Default layer and move them to A.
        {
            let n = &mut d.track_mut(0).unwrap().notes;
            n.clear_selection();
            n.select_range(480, 1200, false);
        }
        let op = move_selected_to_layer(&d, 0, &[NoteTarget::Track(0)], a.clip).unwrap();
        apply(&mut d, &mut h, op);
        let l = layers_of(&d, 0);
        assert_eq!((l[0].notes, l[1].notes), (5, 3));
        assert_eq!(all_notes(&d), flat, "nothing lost, nothing changed");
        // And back: select all of A, move to Default.
        let at = a.target(0);
        d.notes_of_mut(a.content).unwrap().select_all();
        let op = move_selected_to_layer(&d, 0, &[at], l[0].clip).unwrap();
        apply(&mut d, &mut h, op);
        let l = layers_of(&d, 0);
        assert_eq!((l[0].notes, l[1].notes), (8, 0));
        assert_eq!(all_notes(&d), flat);
        // Move 3 again, then delete the layer keeping the notes.
        d.track_mut(0).unwrap().notes.clear_selection();
        d.track_mut(0).unwrap().notes.select_range(0, 720, false);
        let op = move_selected_to_layer(&d, 0, &[NoteTarget::Track(0)], a.clip).unwrap();
        apply(&mut d, &mut h, op);
        let op = delete_layer(&d, 0, a.clip, true).unwrap();
        apply(&mut d, &mut h, op);
        assert_eq!(layers_of(&d, 0).len(), 1);
        assert_eq!(all_notes(&d), flat);
        h.undo(&mut d).unwrap();
        assert_eq!(layers_of(&d, 0)[1].notes, 3);
        // Delete with its notes: they are gone, and undo brings them back.
        let op = delete_layer(&d, 0, a.clip, false).unwrap();
        apply(&mut d, &mut h, op);
        assert_eq!(all_notes(&d).len(), 5);
        h.undo(&mut d).unwrap();
        assert_eq!(all_notes(&d), flat);
        // A locked destination refuses.
        let op = set_layer_flags(&d, a.clip, true, true).unwrap();
        apply(&mut d, &mut h, op);
        d.track_mut(0).unwrap().notes.select_all();
        assert!(move_selected_to_layer(&d, 0, &[NoteTarget::Track(0)], a.clip).is_err());
        assert!(delete_layer(&d, 0, layers_of(&d, 0)[0].clip, true).is_err());
    }
}
