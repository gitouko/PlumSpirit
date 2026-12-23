//! v1.4 (owner direction 2026-12-02, D14-011): labels for features that came from Spiderweb 1.8.3 (© 2026 Kanade
//! Tachibana, MIT; credited in About and THIRD_PARTY_NOTICES) where PlumSpirit already had a feature with the same or a
//! similar purpose. The tool panel shows a "Spiderweb" tag beside each one; hovering it says which PlumSpirit feature
//! is alike and what is noticeably different, so the community can pick the one whose result they want. The Help page
//! "Spiderweb features in PlumSpirit" lists the same table.

/// One Spiderweb-derived feature.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpwLabel {
    /// The tool id.
    pub tool: &'static str,
    /// The function switch (`""`: the whole tool).
    pub function: &'static str,
    /// Where it lives in PlumSpirit.
    pub feature: &'static str,
    /// The Spiderweb feature it follows.
    pub from: &'static str,
    /// PlumSpirit's own feature with the same or a similar purpose (empty: none).
    pub like: &'static str,
    /// What is noticeably different.
    pub differs: &'static str,
}

const fn l(
    tool: &'static str, function: &'static str, feature: &'static str, from: &'static str, like: &'static str,
    differs: &'static str,
) -> SpwLabel {
    SpwLabel { tool, function, feature, from, like, differs }
}

/// Every labeled feature, in the order the Help page lists them.
pub const LABELS: &[SpwLabel] = &[
    l(
        "strum",
        "n12",
        "Strum ▸ Spiderweb strum rules",
        "Strum",
        "Strum's own functions (n01 – n11)",
        "One note of each chord stays put and the others move by steps that grow or shrink by a tension; PlumSpirit's Strum spreads the whole chord by its direction and curve settings.",
    ),
    l(
        "claw",
        "n12",
        "Claw Machine ▸ Spiderweb claw rules",
        "Claw machine",
        "Claw Machine's own functions (n01 – n11)",
        "Works in periods (a chosen slice of every period thrown away) or keeps / drops whole notes, keys or chords in turn; PlumSpirit's Claw Machine picks notes by its own grab patterns.",
    ),
    l(
        "chop",
        "n12",
        "Chopper ▸ Spiderweb chop rhythm",
        "Chop",
        "Chopper's own functions",
        "A named rhythm (Even, Swing, Gallop, Triplets …) repeats from each note's start, touching notes counted as one; PlumSpirit's Chopper cuts by its grid and density settings.",
    ),
    l(
        "duplicate",
        "n13",
        "Duplicate ▸ Spiderweb copy along a path",
        "Copy along a path",
        "Duplicate n05 Along a path",
        "The path runs through points B – E and the copies' corner slides from point to point (half copies fill the turns, Subchannels per copy, flips, which copy stays on top, bent stretches, a Speed curve, growing and turning copies); n05 follows a drawn curve at a fixed spacing.",
    ),
    l(
        "gen.lines",
        "c32_wide_pen",
        "Lines ▸ Wide Pen",
        "Thickness (wide pen)",
        "Lines c04 Line Thickness",
        "One note per covered key for as long as a round (or flat-ended, tapered) band covers it, wider in time on steep parts; c04 stacks copies of the line on neighboring rows.",
    ),
    l(
        "gen.lines",
        "c31_glissando_run",
        "Lines ▸ Glissando Run",
        "Glissando",
        "Lines c20 Scale/Pitch Snap",
        "Only the picked keys sound, one short note each in the order the line crosses them; c20 snaps every note of the line to the scale.",
    ),
    l(
        "gen.custom",
        "c26_nested_fill",
        "Custom Shape ▸ Nested Fill",
        "Nested fill",
        "Custom Shape c10 Configurable Fill Strategy",
        "The inside is filled with smaller copies of the shape (or even bands), each step on its own Subchannel; c10 fills with patterns of the cells.",
    ),
    l(
        "gen.custom",
        "c27_ripples",
        "Custom Shape ▸ Ripples",
        "Ripples",
        "Custom Shape c10 Configurable Fill Strategy",
        "Rings grow from the shapes drawn inside the outline out to it, a Subchannel per ring; c10 fills the whole inside alike.",
    ),
    l(
        "gen.custom",
        "c33_spiderweb_engine",
        "Custom Shape ▸ Spiderweb Shape Engine",
        "Custom shape (outline, fill, spam, outline spam) and its Tiles",
        "Custom Shape c08 Filled Generation and c22 Repeat / Tile",
        "Notes come from Spiderweb's own row rules (rounded row edges, the spam gate's ends and start), in the generation box with the generator's velocity, and its Tiles repeat another drawing cut at the outline, a Subchannel per tile; c08 fills and c22 repeats the whole shape on PlumSpirit's Resolution grid with its other functions.",
    ),
    l(
        "gen.custom",
        "c24_shape_a_b_morph",
        "Custom Shape ▸ Shape A→B Morph (spacing, Subchannels in turn)",
        "Add between",
        "Custom Shape c24 Shape A→B Morph (PlumSpirit's own)",
        "The morph is PlumSpirit's; its Spacing and Subchannels in turn follow Spiderweb's Add Between. Add Between's hand-made key steps and open-line pairs are not part of it.",
    ),
    l(
        "gate_shaper",
        "n01",
        "Gate Shaper ▸ Fill gaps",
        "Fill gaps",
        "Legato",
        "Each note runs to the next start on its key (or the next note anywhere), with Spiderweb's choice for notes starting together; Legato joins by its own reach and overlap settings.",
    ),
    l(
        "gate_shaper",
        "n02",
        "Gate Shaper ▸ Gate-aware flip",
        "Gate aware flip",
        "Advanced Flip",
        "Each key row is reversed with the gaps between notes kept as gaps (velocities can stay in place); Advanced Flip mirrors the notes themselves.",
    ),
    l(
        "gate_shaper",
        "n04",
        "Gate Shaper ▸ Wrapped slices",
        "Trim shape (Wrapped slices)",
        "Slice",
        "Each key row's run is cut into slices that take Subchannels in turn; Slice cuts the notes at lines you draw.",
    ),
    l(
        "gate_shaper",
        "n05",
        "Gate Shaper ▸ Sustain",
        "Sustain",
        "Legato",
        "Notes hold until the next note on the key (or a fixed gap / longest hold), as a sustain pedal would; Legato only closes gaps.",
    ),
    l(
        "gate_shaper",
        "n10",
        "Gate Shaper ▸ Gate range",
        "Spam gate Range",
        "Chopper",
        "The gate goes from one length to another across the notes along a graph (every whole-tick gate an equal share), in time or by keys; Chopper cuts with one grid.",
    ),
    l(
        "gate_shaper",
        "n11",
        "Gate Shaper ▸ Gate-sensitive merge",
        "Gate sensitive merge",
        "Join / Glue",
        "A whole group (track or Subchannel) slides key row by key row until it meets the others' notes; Join / Glue joins touching notes into one.",
    ),
    l(
        "gate_shaper",
        "n12",
        "Gate Shaper ▸ Mould (cut by notes)",
        "Cut with this shape",
        "Clipping Mask",
        "The first group's own notes are the walls (key by key, slivers under a quarter dropped); Clipping Mask cuts with a drawn outline.",
    ),
    l(
        "tumours_v2",
        "n22",
        "Tumours V2 ▸ Spiderweb note raster",
        "Tumour",
        "Tumours V2's own step raster",
        "The grown line is Spiderweb's tumour path either way; with this on its notes are exactly Spiderweb's (one note per key row the line crosses), off it is drawn on PlumSpirit's step grid.",
    ),
    l(
        "liquify_colors",
        "",
        "Liquify Colors",
        "Recolor ▸ Liquify",
        "Paint Color",
        "A brush pushes, twirls, pinches or bulges the notes' Subchannel colors like an image editor's Liquify, Restore / Smooth work on the drags before them and Freeze keeps spots still; Paint Color sets the color where you paint. Notes never move. The drags are kept while the window is open and Apply bakes them, where Spiderweb keeps the map with the shape.",
    ),
    l(
        "recolor",
        "",
        "Recolor",
        "Recolor",
        "Paint Color / Paint V2",
        "Shuffles, scatters or clumps the notes' existing colors over the notes' box (and stirs them round a center); Paint Color sets colors by brush or rule.",
    ),
    l(
        "gen.hz_bass",
        "",
        "Hz Bass Generator",
        "Hz bass",
        "HZ-Chop (built-in plugin)",
        "Makes the Hz bass from a tone, key and cents with gates and slides as Spiderweb does; HZ-Chop chops existing notes into Hz.",
    ),
    l(
        "gen.funnel",
        "",
        "Funnel Generator",
        "Funnels",
        "",
        "Follows Spiderweb's funnel as it was in Spiderweb 1.4, with PlumSpirit's own options added (its gate steps follow the older gate0 / gate1 rule); funnels in Spiderweb 1.8.3 projects open with 1.8.3's gate Range, except Hz bass funnels.",
    ),
];

/// The label of a tool's function (`function` = its switch), else of the whole tool when `function` is empty.
pub fn label(tool: &str, function: &str) -> Option<&'static SpwLabel> {
    LABELS.iter().find(|l| l.tool == tool && l.function == function)
}

impl SpwLabel {
    /// The hover text of the tag.
    pub fn hover(&self) -> String {
        let like =
            if self.like.is_empty() { String::new() } else { format!(" Similar PlumSpirit feature: {}.", self.like) };
        format!("From Spiderweb 1.8.3's {} (credited in Help ▸ About).{like} Different: {}", self.from, self.differs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transform::definition;

    /// Every label names a tool and function that exist, says what differs, and is US English.
    #[test]
    fn every_label_points_at_a_real_tool_function() {
        for lb in LABELS {
            let def = definition::find(lb.tool).unwrap_or_else(|| panic!("{}: no such tool", lb.tool));
            if !lb.function.is_empty() {
                assert!(def.functions.iter().any(|f| f.switch == lb.function), "{} {}", lb.tool, lb.function);
            }
            assert!(lb.differs.ends_with('.'), "{}", lb.feature);
            for w in ["colour", "centre", "neighbour", "behaviour"] {
                assert!(!lb.differs.to_lowercase().contains(w), "{}", lb.feature);
            }
            assert!(label(lb.tool, lb.function).is_some());
        }
        assert!(label("strum", "n01").is_none());
    }
}
