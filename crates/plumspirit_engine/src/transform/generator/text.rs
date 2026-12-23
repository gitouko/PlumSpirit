//! Text MIDI Art (v1.2 contract §021, `gen.text`): typed text drawn as note art in the generation box, with
//! PlumSpirit's own single-stroke font ("PlumSpirit Line": capitals six units high, lower case four, descenders two,
//! every letter a few straight strokes) so a preset makes the same notes on every computer, whatever fonts are
//! installed.
//!
//! The text is laid out in font units (lines split at a line break or the two characters `\n`), each stroke drawn with
//! a round pen of the Stroke width, and rasterized on the box's grid: one column per grid step, one row per key. Base:
//! the filled letters fitted into the box (proportions kept), left aligned, one note per run of filled cells.
//!
//! Functions (ids `c01` – `c21`), in this order:
//!
//! * per letter, in its own coordinates: c14 scale, c13 rotation, c05
//!   italic shear, c06 / c07 underline / overline / strike-through pieces;
//! * layout: c08 letter spacing from a start to an end value, c09 word spacing and justification, c10 leading and
//!   alignment, c15 a vertical wave, then c11 a path baseline (sine, zigzag or a formula) or c12 a circle (letters
//!   turned along it);
//! * the whole text: c16 perspective, c21 rotation / scale / flips, c17
//!   layered copies (offset, fading, each its own Subchannel step);
//! * raster: the strokes drawn with the pen (the base); c02 fills the areas the strokes close in (solid letters); c01
//!   keeps only the edge of that area; c03 adds the strokes one cell wide (alone: instead of the area); then c04 bold
//!   dilation and c18 mosaic tiles;
//! * notes: c19 gate by the local stroke width, c20 a palette of Subchannel offsets by letter, word, line or band.
//!
//! v1.3 (V13-TEXT-FONT): the Font setting (`text.font`) picks an installed font family instead of PlumSpirit Line. The
//! app reads the font file ([`set_text_fonts`]); its glyph outlines are scaled so a capital is six units high and drawn
//! as filled shapes (nonzero winding at each cell's centre, plus every cell the outline passes through so thin strokes
//! stay). Stroke width then only sets the underline, overline and strike-through. A family that is not installed is
//! drawn with PlumSpirit Line and the run says so. An empty Font (every preset made before v1.3) is PlumSpirit Line, so
//! those presets make exactly the notes they made.

use super::super::param::*;
use super::super::registry::{BuildCtx, ToolDef, ToolSpec};
use super::super::rng::{Rng, hash};
use super::super::{Kernel, TransformError};
use super::pen::{Brush, Draw};
use super::{Frame, Shapes};
use crate::editor::expr::Expr;
use crate::midi::group_digits;
use crate::spiderweb::text::{FontSource, flatten};
use crate::transform::shared::fast_hash::FastMap;
use std::collections::BTreeSet;
use std::sync::{Arc, OnceLock, RwLock};

/// The built-in font's name (the Font setting's empty value).
pub const BUILT_IN_FONT: &str = "PlumSpirit Line";
/// Longest Font value (a family name).
pub const FONT_NAME_CAP: usize = 256;

/// Installed fonts for Text MIDI Art, supplied by the app (which reads the
/// font files); the engine itself reads no font files.
pub trait TextFonts: Send + Sync {
    /// The family's regular face, or None when it is not installed (or not a readable outline font).
    fn open(&self, family: &str) -> Option<Box<dyn FontSource>>;
}

static TEXT_FONTS: RwLock<Option<Arc<dyn TextFonts>>> = RwLock::new(None);

/// Sets (or, with None, removes) the installed-font reader.
pub fn set_text_fonts(fonts: Option<Arc<dyn TextFonts>>) {
    *TEXT_FONTS.write().unwrap_or_else(|e| e.into_inner()) = fonts;
}

fn text_fonts() -> Option<Arc<dyn TextFonts>> {
    TEXT_FONTS.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The Font value's family: None for the built-in font (empty or its name).
pub fn font_family(value: &str) -> Option<&str> {
    let v = value.trim();
    if v.is_empty() || v.eq_ignore_ascii_case(BUILT_IN_FONT) { None } else { Some(v) }
}

/// The glyphs a text needs, from an installed font (outlines in font units, a capital six high) or the built-in font.
#[derive(Clone, Debug, Default)]
pub struct GlyphSet {
    /// The installed family drawn (None: PlumSpirit Line).
    pub family: Option<String>,
    /// Why a wanted family is not drawn (it was substituted).
    pub substituted: Option<String>,
    glyphs: FastMap<char, Glyph>,
    kern: FastMap<(char, char), f64>,
    space: f64,
}

impl GlyphSet {
    /// The built-in font.
    pub fn built_in() -> GlyphSet {
        GlyphSet::default()
    }

    /// The glyphs of `text`'s characters in `font` (an installed font).
    pub fn from_source(family: &str, font: &dyn FontSource, text: &str) -> GlyphSet {
        let cap = font.cap();
        let cap = if cap.is_finite() && cap > 0.05 { cap } else { 0.7 };
        let s = 6.0 / cap;
        // 0.01 font units of flattening error at most.
        let tol = 0.01 / s;
        let chars: BTreeSet<char> = expand(text).chars().filter(|c| !c.is_whitespace()).collect();
        let mut glyphs = FastMap::default();
        for &c in &chars {
            let (adv, contours) = font.glyph(c);
            let mut lines = Vec::new();
            for k in contours {
                if k.is_empty() {
                    continue;
                }
                let mut pts: Vec<(f64, f64)> = if k.len() >= 4 { flatten(&k, tol) } else { k.clone() }
                    .into_iter()
                    .filter(|p| p[0].is_finite() && p[1].is_finite())
                    .map(|p| (p[0] * s, p[1] * s))
                    .collect();
                pts.dedup();
                if pts.len() < 2 {
                    continue;
                }
                if pts.first() != pts.last() {
                    pts.push(pts[0]);
                }
                lines.push(pts);
            }
            let adv = if adv.is_finite() { (adv * s).max(0.0) } else { 6.0 };
            glyphs.insert(c, Glyph { advance: adv, lines, gap: 0.0, fill: true });
        }
        let mut kern = FastMap::default();
        for line in expand(text).split('\n') {
            let v: Vec<char> = line.chars().collect();
            for w in v.windows(2) {
                if !w[0].is_whitespace() && !w[1].is_whitespace() {
                    let k = font.kerning(w[0], w[1]) * s;
                    if k.is_finite() && k != 0.0 {
                        kern.insert((w[0], w[1]), k);
                    }
                }
            }
        }
        let space = font.glyph(' ').0 * s;
        GlyphSet {
            family: Some(family.to_owned()),
            substituted: None,
            glyphs,
            kern,
            space: if space.is_finite() && space > 0.0 { space } else { 2.0 },
        }
    }

    /// The glyphs for the Font value `font` and `text`: the installed
    /// family through the app's reader, else the built-in font (saying so).
    pub fn resolve(font: &str, text: &str) -> GlyphSet {
        let Some(family) = font_family(font) else {
            return GlyphSet::built_in();
        };
        match text_fonts().and_then(|f| f.open(family)) {
            Some(src) => GlyphSet::from_source(family, src.as_ref(), text),
            None => GlyphSet {
                substituted: Some(format!(
                    "The font \u{201c}{family}\u{201d} is not installed here: the text is drawn with {BUILT_IN_FONT}."
                )),
                ..GlyphSet::built_in()
            },
        }
    }

    /// Outline glyphs (an installed font)?
    pub fn outline(&self) -> bool {
        self.family.is_some()
    }

    fn glyph(&self, c: char) -> Glyph {
        if self.outline() {
            if let Some(g) = self.glyphs.get(&c) {
                return g.clone();
            }
        }
        glyph(c)
    }

    fn kerning(&self, a: char, b: char) -> f64 {
        self.kern.get(&(a, b)).copied().unwrap_or(0.0)
    }
}

/// The text with `\n` (two characters) as a line break, as laid out.
fn expand(text: &str) -> String {
    text.replace("\\n", "\n").replace('\r', "")
}

pub const TEXT: ToolDef = ToolDef { id: "gen.text", spec: text_spec, build: text_build };

/// The 21 functions (catalog id, name, order).
pub const FUNCTIONS: &[(&str, &str, u16)] = &[
    ("c01_outline", "Outline-Only Glyphs", 10),
    ("c02_filled", "Filled Glyph Raster", 20),
    ("c03_skeleton", "Stroke Skeleton", 30),
    ("c04_bold", "Bold Dilation", 40),
    ("c05_italic", "Italic / Shear", 50),
    ("c06_under_over", "Underline and Overline", 60),
    ("c07_strike", "Strike-Through", 70),
    ("c08_tracking", "Letter Spacing Curve", 80),
    ("c09_words", "Word Spacing and Justification", 90),
    ("c10_lines", "Multiline Layout and Leading", 100),
    ("c11_path", "Path Baseline", 110),
    ("c12_arc", "Circular / Arc Baseline", 120),
    ("c13_rotate", "Per-Letter Rotation", 130),
    ("c14_scale", "Per-Letter Scaling", 140),
    ("c15_wave", "Per-Letter Vertical Wave", 150),
    ("c16_perspective", "Perspective / Depth", 160),
    ("c17_layers", "Layered Copies", 170),
    ("c18_mosaic", "Fragmentation / Mosaic", 180),
    ("c19_gate_width", "Gate by Stroke Width", 190),
    ("c20_palette", "Palette to Subchannels", 200),
    ("c21_transform", "Combined Transform", 210),
];

/// Most raster cells one run draws on.
pub const CELL_CAP: u64 = 4_000_000;
/// Most raster columns: a finer box draws every column over several grid steps (still on the grid).
pub const COL_CAP: u64 = 16_384;
/// Most characters laid out.
pub const CHAR_CAP: usize = 2_000;

const FITS: &[&str] = &["Stretch to the box", "Fit the box (keep proportions)", "Letter height in rows"];
const ALIGNS: &[&str] = &["Left", "Center", "Right"];
const SHAPES: &[&str] = &["Rise", "Fall", "Hill", "Valley"];
const PATHS: &[&str] = &["Sine", "Zigzag", "Formula y(x)"];
const ARC_DIRS: &[&str] = &["Clockwise, letters outside", "Counterclockwise, letters inside"];
const DEPTHS: &[&str] = &["Recede to the right", "Recede to the left", "Recede upward", "Recede downward"];
const PALETTE_BY: &[&str] = &["Letter", "Word", "Line", "Row bands", "Column bands", "Copy"];

/// PlumSpirit Line: each character's strokes on the font grid (x right, y up; baseline 0, capitals 6, lower case 4,
/// descenders −2): polylines separated by `|`, points `x,y` separated by spaces (one point = a dot).
const FONT: &[(char, &str)] = &[
    ('A', "0,0 2,6 4,0|1,3 3,3"),
    ('B', "0,0 0,6 3,6 4,5 4,4 3,3 0,3|3,3 4,2 4,1 3,0 0,0"),
    ('C', "4,5 3,6 1,6 0,5 0,1 1,0 3,0 4,1"),
    ('D', "0,0 0,6 3,6 4,5 4,1 3,0 0,0"),
    ('E', "4,6 0,6 0,0 4,0|0,3 3,3"),
    ('F', "4,6 0,6 0,0|0,3 3,3"),
    ('G', "4,5 3,6 1,6 0,5 0,1 1,0 3,0 4,1 4,3 2,3"),
    ('H', "0,0 0,6|4,0 4,6|0,3 4,3"),
    ('I', "0,6 2,6|1,6 1,0|0,0 2,0"),
    ('J', "4,6 4,1 3,0 1,0 0,1"),
    ('K', "0,0 0,6|4,6 0,2|1,3 4,0"),
    ('L', "0,6 0,0 4,0"),
    ('M', "0,0 0,6 2,3 4,6 4,0"),
    ('N', "0,0 0,6 4,0 4,6"),
    ('O', "1,0 0,1 0,5 1,6 3,6 4,5 4,1 3,0 1,0"),
    ('P', "0,0 0,6 3,6 4,5 4,4 3,3 0,3"),
    ('Q', "1,0 0,1 0,5 1,6 3,6 4,5 4,1 3,0 1,0|2,2 4,0"),
    ('R', "0,0 0,6 3,6 4,5 4,4 3,3 0,3|2,3 4,0"),
    ('S', "4,5 3,6 1,6 0,5 0,4 1,3 3,3 4,2 4,1 3,0 1,0 0,1"),
    ('T', "0,6 4,6|2,6 2,0"),
    ('U', "0,6 0,1 1,0 3,0 4,1 4,6"),
    ('V', "0,6 2,0 4,6"),
    ('W', "0,6 1,0 2,3 3,0 4,6"),
    ('X', "0,0 4,6|0,6 4,0"),
    ('Y', "0,6 2,3 4,6|2,3 2,0"),
    ('Z', "0,6 4,6 0,0 4,0"),
    ('a', "4,4 4,0|4,3 3,4 1,4 0,3 0,1 1,0 3,0 4,1"),
    ('b', "0,6 0,0|0,1 1,0 3,0 4,1 4,3 3,4 1,4 0,3"),
    ('c', "4,3 3,4 1,4 0,3 0,1 1,0 3,0 4,1"),
    ('d', "4,6 4,0|4,1 3,0 1,0 0,1 0,3 1,4 3,4 4,3"),
    ('e', "0,2 4,2 4,3 3,4 1,4 0,3 0,1 1,0 4,0"),
    ('f', "3,6 2,6 1,5 1,0|0,4 3,4"),
    ('g', "4,4 4,-1 3,-2 1,-2 0,-1|4,3 3,4 1,4 0,3 0,1 1,0 3,0 4,1"),
    ('h', "0,6 0,0|0,3 1,4 3,4 4,3 4,0"),
    ('i', "0,4 0,0|0,6"),
    ('j', "1,4 1,-1 0,-2|1,6"),
    ('k', "0,6 0,0|3,4 0,1|1,2 3,0"),
    ('l', "0,6 0,1 1,0"),
    ('m', "0,0 0,4|0,3 1,4 2,3 2,0|2,3 3,4 4,3 4,0"),
    ('n', "0,0 0,4|0,3 1,4 3,4 4,3 4,0"),
    ('o', "1,0 0,1 0,3 1,4 3,4 4,3 4,1 3,0 1,0"),
    ('p', "0,4 0,-2|0,3 1,4 3,4 4,3 4,1 3,0 1,0 0,1"),
    ('q', "4,4 4,-2|4,3 3,4 1,4 0,3 0,1 1,0 3,0 4,1"),
    ('r', "0,0 0,4|0,3 1,4 3,4"),
    ('s', "4,4 1,4 0,3 1,2 3,2 4,1 3,0 0,0"),
    ('t', "1,6 1,1 2,0 3,0|0,4 3,4"),
    ('u', "0,4 0,1 1,0 3,0 4,1|4,4 4,0"),
    ('v', "0,4 2,0 4,4"),
    ('w', "0,4 1,0 2,2 3,0 4,4"),
    ('x', "0,0 4,4|0,4 4,0"),
    ('y', "0,4 2,1|4,4 1,-2"),
    ('z', "0,4 4,4 0,0 4,0"),
    ('0', "1,0 0,1 0,5 1,6 3,6 4,5 4,1 3,0 1,0|1,1 3,5"),
    ('1', "0,5 1,6 1,0|0,0 2,0"),
    ('2', "0,5 1,6 3,6 4,5 4,4 0,0 4,0"),
    ('3', "0,5 1,6 3,6 4,5 4,4 3,3 1,3|3,3 4,2 4,1 3,0 1,0 0,1"),
    ('4', "3,0 3,6 0,2 4,2"),
    ('5', "4,6 0,6 0,3 3,3 4,2 4,1 3,0 0,0"),
    ('6', "4,5 3,6 1,6 0,5 0,1 1,0 3,0 4,1 4,2 3,3 0,3"),
    ('7', "0,6 4,6 1,0"),
    ('8', "1,3 0,4 0,5 1,6 3,6 4,5 4,4 3,3 1,3 0,2 0,1 1,0 3,0 4,1 4,2 3,3"),
    ('9', "4,3 1,3 0,4 0,5 1,6 3,6 4,5 4,1 3,0 1,0 0,1"),
    ('.', "0,0"),
    (',', "1,1 1,0 0,-1"),
    ('!', "0,6 0,2|0,0"),
    ('?', "0,5 1,6 3,6 4,5 4,4 2,3 2,2|2,0"),
    ('-', "0,3 3,3"),
    ('+', "0,3 4,3|2,1 2,5"),
    ('=', "0,2 4,2|0,4 4,4"),
    (':', "0,1|0,4"),
    (';', "0,4|1,1 1,0 0,-1"),
    ('/', "0,0 4,6"),
    ('\\', "0,6 4,0"),
    ('(', "2,6 1,5 1,1 2,0"),
    (')', "0,6 1,5 1,1 0,0"),
    ('[', "2,6 0,6 0,0 2,0"),
    (']', "0,6 2,6 2,0 0,0"),
    ('{', "2,6 1,5 1,4 0,3 1,2 1,1 2,0"),
    ('}', "0,6 1,5 1,4 2,3 1,2 1,1 0,0"),
    ('<', "4,5 0,3 4,1"),
    ('>', "0,5 4,3 0,1"),
    ('\'', "0,6 0,4"),
    ('"', "0,6 0,4|2,6 2,4"),
    ('`', "0,6 1,5"),
    ('*', "2,1 2,5|0,2 4,4|0,4 4,2"),
    ('#', "1,0 1,6|3,0 3,6|0,2 4,2|0,4 4,4"),
    ('%', "0,0 4,6|0,6|4,0"),
    ('&', "4,0 1,5 2,6 3,5 0,2 0,1 1,0 2,0 4,2"),
    ('@', "3,2 3,4 1,4 1,2 3,2 4,2 4,5 3,6 1,6 0,5 0,1 1,0 4,0"),
    ('$', "4,5 3,6 1,6 0,5 0,4 1,3 3,3 4,2 4,1 3,0 1,0 0,1|2,7 2,-1"),
    ('_', "0,-1 4,-1"),
    ('^', "0,4 2,6 4,4"),
    ('~', "0,3 1,4 3,2 4,3"),
    ('|', "0,7 0,-1"),
];

/// One glyph: advance and polylines (font units).
#[derive(Clone, Debug)]
pub struct Glyph {
    pub advance: f64,
    pub lines: Vec<Vec<(f64, f64)>>,
    /// Space after the letter included in `advance` (2 for PlumSpirit
    /// Line, 0 for an installed font, whose advance has its own).
    pub gap: f64,
    /// Closed outlines to fill (an installed font) rather than strokes.
    pub fill: bool,
}

/// The parsed font.
pub fn font() -> &'static FastMap<char, Glyph> {
    static F: OnceLock<FastMap<char, Glyph>> = OnceLock::new();
    F.get_or_init(|| {
        FONT.iter()
            .map(|&(c, s)| {
                let lines: Vec<Vec<(f64, f64)>> = s
                    .split('|')
                    .map(|l| {
                        l.split_whitespace()
                            .filter_map(|pt| {
                                let (x, y) = pt.split_once(',')?;
                                Some((x.parse().ok()?, y.parse().ok()?))
                            })
                            .collect()
                    })
                    .collect();
                let w = lines.iter().flatten().map(|p| p.0).fold(0.0f64, f64::max);
                (c, Glyph { advance: w + 2.0, lines, gap: 2.0, fill: false })
            })
            .collect()
    })
}

/// A character's glyph: the font's, a capital for an unknown lower-case letter, else a box.
fn glyph(c: char) -> Glyph {
    let f = font();
    if let Some(g) = f.get(&c) {
        return g.clone();
    }
    if let Some(g) = c.to_uppercase().next().and_then(|u| f.get(&u)) {
        return g.clone();
    }
    Glyph {
        advance: 6.0,
        lines: vec![vec![(0.0, 0.0), (0.0, 6.0), (4.0, 6.0), (4.0, 0.0), (0.0, 0.0)]],
        gap: 2.0,
        fill: false,
    }
}

fn text_spec() -> ToolSpec {
    let own = vec![
        super::seed_spec(),
        text("text.text", "Text", CHAR_CAP, "Hi\\nOK"),
        text("text.font", "Font", FONT_NAME_CAP, ""),
        choice("text.fit", "Size", FITS, 0),
        int("text.rows", "Letter height (rows)", 3, 128, 12),
        float("text.aspect", "Width of a row (grid steps)", 0.1, 16.0, 1.0, ""),
        float("text.pen", "Stroke width (font units)", 0.2, 4.0, 1.0, ""),
        float("text.tracking", "Letter spacing (font units)", -4.0, 40.0, 0.0, ""),
        flag("c01_outline", "Outline-Only Glyphs", false),
        flag("c02_filled", "Filled Glyph Raster", false),
        flag("c03_skeleton", "Stroke Skeleton", false),
        flag("c04_bold", "Bold Dilation", false),
        int("c04_bold.cols", "Grow along time (steps)", 0, 32, 1),
        int("c04_bold.rows", "Grow across keys (rows)", 0, 32, 1),
        flag("c05_italic", "Italic / Shear", false),
        float("c05_italic.slant", "Slant (units across per unit up)", -2.0, 2.0, 0.25, ""),
        flag("c06_under_over", "Underline and Overline", false),
        flag("c06_under_over.under", "Underline", true),
        flag("c06_under_over.over", "Overline", false),
        flag("c07_strike", "Strike-Through", false),
        flag("c08_tracking", "Letter Spacing Curve", false),
        float("c08_tracking.from", "Spacing at the first letter (units)", -4.0, 40.0, 0.0, ""),
        float("c08_tracking.to", "Spacing at the last letter (units)", -4.0, 40.0, 4.0, ""),
        flag("c09_words", "Word Spacing and Justification", false),
        float("c09_words.space", "Space width (units)", 0.0, 40.0, 6.0, ""),
        flag("c09_words.justify", "Justify every line to the longest", true),
        flag("c10_lines", "Multiline Layout and Leading", false),
        float("c10_lines.leading", "Leading", 50.0, 400.0, 100.0, "%"),
        choice("c10_lines.align", "Alignment", ALIGNS, 1),
        flag("c11_path", "Path Baseline", false),
        choice("c11_path.shape", "Path", PATHS, 0),
        float("c11_path.amp", "Height (units)", 0.0, 100.0, 3.0, ""),
        float("c11_path.period", "Period (units)", 1.0, 1000.0, 24.0, ""),
        text("c11_path.formula", "y(x)", 1000, "3*sin(x/4)"),
        flag("c11_path.turn", "Turn the letters along the path", true),
        flag("c12_arc", "Circular / Arc Baseline", false),
        float("c12_arc.radius", "Radius (units)", 2.0, 2000.0, 20.0, ""),
        float("c12_arc.start", "Start angle (degrees, 0 = top)", -360.0, 360.0, -60.0, ""),
        choice("c12_arc.dir", "Direction", ARC_DIRS, 0),
        flag("c13_rotate", "Per-Letter Rotation", false),
        float("c13_rotate.angle", "Angle (degrees)", -360.0, 360.0, 15.0, ""),
        float("c13_rotate.step", "More per letter (degrees)", -360.0, 360.0, 0.0, ""),
        float("c13_rotate.random", "Random up to (degrees)", 0.0, 180.0, 0.0, ""),
        flag("c14_scale", "Per-Letter Scaling", false),
        float("c14_scale.from", "Scale at the low point", 10.0, 400.0, 60.0, "%"),
        float("c14_scale.to", "Scale at the high point", 10.0, 400.0, 140.0, "%"),
        choice("c14_scale.shape", "Curve", SHAPES, 0),
        flag("c15_wave", "Per-Letter Vertical Wave", false),
        float("c15_wave.amp", "Height (units)", 0.0, 100.0, 2.0, ""),
        float("c15_wave.period", "Period (letters)", 1.0, 1000.0, 6.0, ""),
        float("c15_wave.phase", "Phase (degrees)", -360.0, 360.0, 0.0, ""),
        flag("c16_perspective", "Perspective / Depth", false),
        float("c16_perspective.depth", "Depth", 0.0, 1000.0, 150.0, "%"),
        choice("c16_perspective.dir", "Direction", DEPTHS, 0),
        flag("c17_layers", "Layered Copies", false),
        int("c17_layers.copies", "Copies", 1, 16, 2),
        float("c17_layers.dx", "Offset along time (units)", -100.0, 100.0, 1.0, ""),
        float("c17_layers.dy", "Offset across keys (units)", -100.0, 100.0, -1.0, ""),
        float("c17_layers.fade", "Velocity per copy", 1.0, 100.0, 60.0, "%"),
        int("c17_layers.sub", "Subchannel step per copy", -64, 64, 1),
        flag("c18_mosaic", "Fragmentation / Mosaic", false),
        int("c18_mosaic.cols", "Tile width (steps)", 1, 256, 4),
        int("c18_mosaic.rows", "Tile height (rows)", 1, 128, 3),
        int("c18_mosaic.gap", "Gap (steps and rows)", 0, 16, 1),
        float("c18_mosaic.keep", "Tiles kept", 0.0, 100.0, 80.0, "%"),
        flag("c19_gate_width", "Gate by Stroke Width", false),
        float("c19_gate_width.min", "Gate of the thinnest strokes", 1.0, 100.0, 35.0, "%"),
        flag("c20_palette", "Palette to Subchannels", false),
        list("c20_palette.subs", "Palette (Subchannel offsets)", -64, 64, 32, &[0, 1, 2]),
        choice("c20_palette.by", "Color by", PALETTE_BY, 0),
        int("c20_palette.band", "Band size (rows or steps)", 1, 4096, 4),
        flag("c21_transform", "Combined Transform", false),
        float("c21_transform.rotate", "Rotate (degrees)", -360.0, 360.0, 10.0, ""),
        float("c21_transform.sx", "Scale along time", 1.0, 1000.0, 100.0, "%"),
        float("c21_transform.sy", "Scale across keys", 1.0, 1000.0, 100.0, "%"),
        flag("c21_transform.flip_h", "Flip along time", false),
        flag("c21_transform.flip_v", "Flip across keys", false),
    ];
    let mut own = own;
    with_help(&mut own, HELP);
    super::spec(
        "gen.text",
        "Text MIDI Art",
        "Draws typed text as note art in the generation box with PlumSpirit's built-in single-stroke font (the same notes on every computer): filled, outlined or as strokes, laid out, bent along paths and transformed.",
        own,
        FUNCTIONS,
    )
}

const HELP: &[(&str, &str)] = &[
    (
        "text.text",
        "The text to draw; a line break (or the two characters \\n) starts a new line. Letters the font lacks are drawn as their capital or a box.",
    ),
    (
        "text.font",
        "The font family: empty is PlumSpirit Line, the built-in single-stroke font that makes the same notes on every computer. An installed font is drawn as filled letters (its own shapes, spacing and kerning); the same font file always makes the same notes; a computer without it draws PlumSpirit Line and says so.",
    ),
    (
        "text.fit",
        "Stretch fills the box, Fit the box keeps the letters' proportions inside it, Letter height draws capitals the given number of rows high from the box's start.",
    ),
    ("text.rows", "How many rows high a capital letter is, used with Letter Height In Rows."),
    ("text.aspect", "How many grid steps wide one row of height is: 1 keeps the font's proportions on the grid."),
    ("text.pen", "How thick the strokes are drawn, in font units (a capital is 6 units high)."),
    ("text.tracking", "Extra space between letters, in font units."),
    (
        "c01_outline",
        "Draws only the edge of the letters (the drawn cells next to an empty one); with Filled Glyph Raster on, the edge of the solid shapes.",
    ),
    ("c02_filled", "Fills the areas the strokes close in (the bowls of B, O, P …), so letters become solid shapes."),
    (
        "c03_skeleton",
        "Draws the letters' strokes one cell wide, whatever the stroke width (alone it replaces the stroked letters; with Outline or Filled on, it is added).",
    ),
    ("c04_bold", "Makes the drawn letters bolder by growing them along time and across keys."),
    ("c04_bold.cols", "How many grid steps the letters grow on each side along time."),
    ("c04_bold.rows", "How many rows the letters grow up and down."),
    ("c05_italic", "Slants the letters: each point moves along time by its height times the slant."),
    (
        "c05_italic.slant",
        "How far a point moves along time per unit of height (0.25 is a usual italic; negative leans back).",
    ),
    ("c06_under_over", "Draws a line under and / or over every letter (it follows the letters' paths and turns)."),
    ("c06_under_over.under", "Draws the underline one unit below the baseline."),
    ("c06_under_over.over", "Draws the overline one unit above the capitals."),
    ("c07_strike", "Draws a line through the middle of every letter."),
    ("c08_tracking", "Changes the space between letters gradually from the first letter to the last."),
    ("c08_tracking.from", "The extra space after the first letter, in font units."),
    ("c08_tracking.to", "The extra space before the last letter, in font units."),
    ("c09_words", "Sets the width of spaces and stretches shorter lines to the longest one."),
    ("c09_words.space", "How wide a space is, in font units (a letter is about 6 wide)."),
    (
        "c09_words.justify",
        "Spreads every line's extra width over its spaces (or its letters when it has none) so all lines are as long as the longest.",
    ),
    ("c10_lines", "Sets the distance between lines and how lines line up."),
    ("c10_lines.leading", "The distance from one line's baseline to the next, as a share of 10 units."),
    ("c10_lines.align", "Lines start together at the left, are centered, or end together at the right."),
    ("c11_path", "Puts the letters on a curved baseline instead of a straight one."),
    ("c11_path.shape", "The baseline's shape: a sine wave, a zigzag or your own formula y(x)."),
    ("c11_path.amp", "How high the sine or zigzag goes above and below the line, in font units."),
    ("c11_path.period", "How long one wave of the sine or zigzag is, in font units."),
    (
        "c11_path.formula",
        "The baseline's height in font units for x, the distance along the text in font units (the expression language of Math Functions).",
    ),
    ("c11_path.turn", "Turns each letter to follow the path's slope; off keeps letters upright."),
    ("c12_arc", "Puts the letters around a circle."),
    ("c12_arc.radius", "The circle's radius, in font units."),
    ("c12_arc.start", "Where the text starts on the circle, in degrees clockwise from the top."),
    ("c12_arc.dir", "Clockwise with the letters standing outside the circle, or counterclockwise with them inside."),
    ("c13_rotate", "Turns every letter around its own center."),
    ("c13_rotate.angle", "How far every letter turns, in degrees (positive is counterclockwise)."),
    ("c13_rotate.step", "How many more degrees each next letter turns."),
    ("c13_rotate.random", "A random extra turn of up to this many degrees per letter (from the seed)."),
    ("c14_scale", "Scales every letter around its center, along a curve over the text."),
    ("c14_scale.from", "The scale at the curve's low point."),
    ("c14_scale.to", "The scale at the curve's high point."),
    (
        "c14_scale.shape",
        "The curve over the letters, from the first letter (left end) to the last (right end): rising, falling, a hill or a valley.",
    ),
    ("c15_wave", "Moves each letter up or down along a sine wave over the text."),
    ("c15_wave.amp", "How far letters move up and down, in font units."),
    ("c15_wave.period", "How many letters one wave lasts."),
    ("c15_wave.phase", "Where on the wave the first letter is, in degrees."),
    ("c16_perspective", "Makes the text recede into the distance: it gets smaller toward one side."),
    ("c16_perspective.depth", "How strongly the far side shrinks: 100 % halves it."),
    ("c16_perspective.dir", "Which side is far away."),
    (
        "c17_layers",
        "Adds offset copies of the text behind it, each softer and on its own Subchannel step (the front copy covers the ones behind).",
    ),
    ("c17_layers.copies", "How many copies are added behind the text."),
    ("c17_layers.dx", "How far each copy is moved along time, in font units."),
    ("c17_layers.dy", "How far each copy is moved across keys, in font units."),
    ("c17_layers.fade", "Each copy's velocity as a share of the one in front."),
    ("c17_layers.sub", "How many Subchannel positions each copy moves."),
    ("c18_mosaic", "Breaks the drawing into tiles with gaps, some tiles dropped (from the seed)."),
    ("c18_mosaic.cols", "How wide a tile is, in grid steps."),
    ("c18_mosaic.rows", "How high a tile is, in rows."),
    ("c18_mosaic.gap", "How much of each tile's end and top is left empty, in steps and rows."),
    ("c18_mosaic.keep", "The share of tiles kept."),
    ("c19_gate_width", "Makes notes in thin parts of the letters shorter: the gate follows the local stroke width."),
    ("c19_gate_width.min", "The gate of the notes in the thinnest parts (the thickest get the set gate)."),
    ("c20_palette", "Spreads the text over Subchannels from a palette of offsets."),
    ("c20_palette.subs", "The Subchannel offsets the palette cycles through."),
    ("c20_palette.by", "What takes the next palette entry: each letter, word, line, copy, or bands of rows or steps."),
    ("c20_palette.band", "How many rows or steps one band is, used with the band choices."),
    ("c21_transform", "Rotates, scales and flips the whole text around its center before it is drawn."),
    ("c21_transform.rotate", "How far the whole text turns, in degrees (counterclockwise)."),
    ("c21_transform.sx", "The text's width as a share."),
    ("c21_transform.sy", "The text's height as a share."),
    ("c21_transform.flip_h", "Mirrors the text along time (reads backwards)."),
    ("c21_transform.flip_v", "Mirrors the text across keys (upside down)."),
];

/// Who drew a stroke: the letter, word, line and copy it belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Who {
    letter: u32,
    word: u32,
    line: u32,
    copy: u32,
}

/// A stroke piece in font units.
#[derive(Clone, Copy, Debug)]
struct Seg {
    a: (f64, f64),
    b: (f64, f64),
    who: Who,
    /// A piece of an installed font's closed outline (filled).
    fill: bool,
}

fn rot(p: (f64, f64), c: (f64, f64), deg: f64) -> (f64, f64) {
    let (s, co) = deg.to_radians().sin_cos();
    let (x, y) = (p.0 - c.0, p.1 - c.1);
    (c.0 + x * co - y * s, c.1 + x * s + y * co)
}

fn curve(shape: usize, u: f64) -> f64 {
    let u = u.clamp(0.0, 1.0);
    match shape {
        0 => u,
        1 => 1.0 - u,
        2 => 1.0 - (2.0 * u - 1.0).abs(),
        _ => (2.0 * u - 1.0).abs(),
    }
}

/// Settings read once at build.
struct Cfg {
    text: String,
    fit: usize,
    rows: f64,
    aspect: f64,
    pen: f64,
    tracking: f64,
    on: [bool; 21],
    p: FastMap<&'static str, f64>,
    flags: FastMap<&'static str, bool>,
    choices: FastMap<&'static str, usize>,
    formula: Option<Expr>,
    palette: Vec<i64>,
    seed: u64,
    /// The glyphs (an installed font's, or PlumSpirit Line).
    font: Arc<GlyphSet>,
}

impl Cfg {
    fn f(&self, k: &str) -> f64 {
        self.p.get(k).copied().unwrap_or(0.0)
    }
    fn b(&self, k: &str) -> bool {
        self.flags.get(k).copied().unwrap_or(false)
    }
    fn c(&self, k: &str) -> usize {
        self.choices.get(k).copied().unwrap_or(0)
    }
    fn on(&self, n: usize) -> bool {
        self.on[n - 1]
    }
}

/// The text's strokes laid out and transformed (font units), and how many letters / words / lines there are.
struct Layout {
    segs: Vec<Seg>,
}

impl Cfg {
    fn lines(&self) -> Vec<Vec<char>> {
        self.text.replace("\\n", "\n").replace('\r', "").split('\n').map(|l| l.chars().collect()).collect()
    }

    fn layout(&self) -> Result<Layout, TransformError> {
        let lines = self.lines();
        let total: usize = lines.iter().map(Vec::len).sum();
        if total > CHAR_CAP {
            return Err(TransformError::Invalid(format!(
                "The text has {} characters (at most {}).",
                group_digits(total as u64),
                group_digits(CHAR_CAP as u64)
            )));
        }
        let space = if self.on(9) {
            self.f("c09_words.space")
        } else if self.font.outline() {
            self.font.space
        } else {
            4.0
        };
        // Pass 1: each line's letters and positions.
        struct Placed {
            c: char,
            x: f64,
            adv: f64,
            gap: f64,
            word: u32,
        }
        let count = lines.iter().flatten().filter(|c| !c.is_whitespace()).count().max(1);
        let mut letter = 0usize;
        let mut word = 0u32;
        let mut placed: Vec<Vec<Placed>> = Vec::new();
        let mut widths = Vec::new();
        for line in &lines {
            let mut x = 0.0;
            let mut row = Vec::new();
            let mut in_word = false;
            let mut prev: Option<char> = None;
            for &c in line {
                if c.is_whitespace() {
                    x += space;
                    if in_word {
                        word += 1;
                        in_word = false;
                    }
                    prev = None;
                    row.push(Placed { c, x, adv: 0.0, gap: 0.0, word });
                    continue;
                }
                in_word = true;
                let g = self.font.glyph(c);
                if self.font.outline() {
                    if let Some(pc) = prev {
                        x += self.font.kerning(pc, c);
                    }
                }
                prev = Some(c);
                let track = if self.on(8) {
                    let u = if count > 1 { letter as f64 / (count - 1) as f64 } else { 0.0 };
                    self.f("c08_tracking.from") + (self.f("c08_tracking.to") - self.f("c08_tracking.from")) * u
                } else {
                    0.0
                };
                row.push(Placed { c, x, adv: g.advance, gap: g.gap, word });
                x += g.advance + self.tracking + track;
                letter += 1;
            }
            if in_word {
                word += 1;
            }
            // The last letter's trailing space does not count.
            let w = row.iter().rev().find(|p| !p.c.is_whitespace()).map_or(0.0, |p| p.x + p.adv - p.gap);
            widths.push(w.max(0.0));
            placed.push(row);
        }
        let longest = widths.iter().copied().fold(0.0f64, f64::max);
        // Justification (c09) and alignment (c10).
        if self.on(9) && self.b("c09_words.justify") {
            for (row, &w) in placed.iter_mut().zip(&widths) {
                let extra = longest - w;
                let letters: Vec<usize> = (0..row.len()).filter(|&i| !row[i].c.is_whitespace()).collect();
                if extra <= 0.0 || letters.len() < 2 {
                    continue;
                }
                let gaps: Vec<usize> = (1..row.len()).filter(|&i| row[i].c.is_whitespace()).collect();
                if gaps.is_empty() {
                    let per = extra / (letters.len() - 1) as f64;
                    for (k, &i) in letters.iter().enumerate() {
                        row[i].x += per * k as f64;
                    }
                } else {
                    let per = extra / gaps.len() as f64;
                    let mut shift = 0.0;
                    for i in 0..row.len() {
                        if row[i].c.is_whitespace() && gaps.contains(&i) {
                            shift += per;
                        }
                        row[i].x += shift;
                    }
                }
            }
        }
        let leading = if self.on(10) { 10.0 * self.f("c10_lines.leading") / 100.0 } else { 10.0 };
        let align = if self.on(10) { self.c("c10_lines.align") } else { 0 };
        let mut segs = Vec::new();
        let mut li = 0u32;
        let mut index = 0usize;
        let mut rng = Rng::new(hash(&[self.seed, 0x7E47]));
        for (n, row) in placed.iter().enumerate() {
            let width = row.iter().rev().find(|p| !p.c.is_whitespace()).map_or(0.0, |p| p.x + p.adv - p.gap);
            let ox = match align {
                1 => (longest - width) / 2.0,
                2 => longest - width,
                _ => 0.0,
            };
            let base_y = -(n as f64) * leading;
            for pl in row {
                if pl.c.is_whitespace() {
                    continue;
                }
                let g = self.font.glyph(pl.c);
                let who = Who { letter: index as u32, word: pl.word, line: li, copy: 0 };
                let u = if count > 1 { index as f64 / (count - 1) as f64 } else { 0.0 };
                // The letter's own strokes (and its decoration pieces).
                let mut lines_g = g.lines.clone();
                let glyph_lines = lines_g.len();
                // (the v1.2 arithmetic exactly for PlumSpirit Line)
                let right = pl.adv - pl.gap + pl.gap;
                if self.on(6) {
                    if self.b("c06_under_over.under") {
                        lines_g.push(vec![(-0.5, -1.0), (right - 0.5, -1.0)]);
                    }
                    if self.b("c06_under_over.over") {
                        lines_g.push(vec![(-0.5, 7.0), (right - 0.5, 7.0)]);
                    }
                }
                if self.on(7) {
                    let y = if pl.c.is_lowercase() { 2.0 } else { 3.0 };
                    lines_g.push(vec![(-0.5, y), (right - 0.5, y)]);
                }
                let cx = (pl.adv - pl.gap) / 2.0;
                let centre = (cx, 3.0);
                let scale = if self.on(14) {
                    let (a, b) = (self.f("c14_scale.from") / 100.0, self.f("c14_scale.to") / 100.0);
                    a + (b - a) * curve(self.c("c14_scale.shape"), u)
                } else {
                    1.0
                };
                let angle = if self.on(13) {
                    let r = self.f("c13_rotate.random");
                    self.f("c13_rotate.angle")
                        + self.f("c13_rotate.step") * index as f64
                        + if r > 0.0 { (rng.unit() * 2.0 - 1.0) * r } else { 0.0 }
                } else {
                    0.0
                };
                let slant = if self.on(5) { self.f("c05_italic.slant") } else { 0.0 };
                let wave = if self.on(15) {
                    self.f("c15_wave.amp")
                        * (std::f64::consts::TAU * index as f64 / self.f("c15_wave.period").max(1.0)
                            + self.f("c15_wave.phase").to_radians())
                        .sin()
                } else {
                    0.0
                };
                let local = |p: (f64, f64)| {
                    let mut q = (centre.0 + (p.0 - centre.0) * scale, centre.1 + (p.1 - centre.1) * scale);
                    if angle != 0.0 {
                        q = rot(q, centre, angle);
                    }
                    (q.0 + slant * q.1, q.1)
                };
                // Placement on the baseline: straight, a path or a circle.
                let gx = ox + pl.x;
                let place = |q: (f64, f64)| -> Result<(f64, f64), TransformError> {
                    let (lx, ly) = (q.0 - cx, q.1 + wave);
                    let xc = gx + cx;
                    if self.on(12) {
                        let r = self.f("c12_arc.radius").max(1e-6);
                        let ccw = self.c("c12_arc.dir") == 1;
                        let phi = self.f("c12_arc.start").to_radians() + if ccw { -xc / r } else { xc / r };
                        let up = if ccw { (-phi.sin(), -phi.cos()) } else { (phi.sin(), phi.cos()) };
                        let pt = (r * phi.sin(), r * phi.cos());
                        let right = (up.1, -up.0);
                        return Ok((
                            pt.0 + lx * right.0 + (ly + base_y) * up.0,
                            pt.1 + lx * right.1 + (ly + base_y) * up.1,
                        ));
                    }
                    if self.on(11) {
                        let y = |x: f64| -> Result<f64, TransformError> {
                            let a = self.f("c11_path.amp");
                            let per = self.f("c11_path.period").max(1e-6);
                            Ok(match self.c("c11_path.shape") {
                                0 => a * (std::f64::consts::TAU * x / per).sin(),
                                1 => {
                                    let ph = (x / per).rem_euclid(1.0);
                                    a * (1.0 - 4.0 * (ph - 0.5).abs())
                                }
                                _ => {
                                    let e = self
                                        .formula
                                        .as_ref()
                                        .ok_or_else(|| TransformError::Invalid("y(x): no formula.".into()))?;
                                    let v = e.eval_vars(&[x]).map_err(|e| {
                                        TransformError::Invalid(format!("y(x): {}.", e.message.trim_end_matches('.')))
                                    })?;
                                    if !v.is_finite() {
                                        return Err(TransformError::Invalid(format!(
                                            "y(x) has no value at x = {x:.3}."
                                        )));
                                    }
                                    v
                                }
                            })
                        };
                        let y0 = y(xc)?;
                        let (ux, uy) = if self.b("c11_path.turn") {
                            let d = (y(xc + 0.05)? - y(xc - 0.05)?) / 0.1;
                            let l = (1.0 + d * d).sqrt();
                            (1.0 / l, d / l)
                        } else {
                            (1.0, 0.0)
                        };
                        let up = (-uy, ux);
                        return Ok((xc + lx * ux + ly * up.0, base_y + y0 + lx * uy + ly * up.1));
                    }
                    Ok((xc + lx, base_y + ly))
                };
                for (k, l) in lines_g.iter().enumerate() {
                    let fill = g.fill && k < glyph_lines;
                    let pts: Vec<(f64, f64)> = l.iter().map(|&p| place(local(p))).collect::<Result<_, _>>()?;
                    if pts.len() == 1 {
                        segs.push(Seg { a: pts[0], b: pts[0], who, fill: false });
                    }
                    for w in pts.windows(2) {
                        segs.push(Seg { a: w[0], b: w[1], who, fill });
                    }
                }
                index += 1;
            }
            li += 1;
        }
        self.whole(&mut segs);
        Ok(Layout { segs })
    }

    /// c16 perspective, c21 transform, c17 copies (the whole text).
    fn whole(&self, segs: &mut Vec<Seg>) {
        if segs.is_empty() {
            return;
        }
        let bbox = |s: &[Seg]| {
            s.iter().flat_map(|g| [g.a, g.b]).fold((f64::MAX, f64::MAX, f64::MIN, f64::MIN), |b, p| {
                (b.0.min(p.0), b.1.min(p.1), b.2.max(p.0), b.3.max(p.1))
            })
        };
        if self.on(16) {
            // Subdivided first: the projection bends straight strokes' places.
            let mut fine = Vec::with_capacity(segs.len());
            for s in segs.iter() {
                let len = ((s.b.0 - s.a.0).powi(2) + (s.b.1 - s.a.1).powi(2)).sqrt();
                let k = (len / 0.5).ceil().clamp(1.0, 64.0) as usize;
                for i in 0..k {
                    let t0 = i as f64 / k as f64;
                    let t1 = (i + 1) as f64 / k as f64;
                    let at = |t: f64| (s.a.0 + (s.b.0 - s.a.0) * t, s.a.1 + (s.b.1 - s.a.1) * t);
                    fine.push(Seg { a: at(t0), b: at(t1), who: s.who, fill: s.fill });
                }
            }
            *segs = fine;
            let (x0, y0, x1, y1) = bbox(segs);
            let (w, h) = ((x1 - x0).max(1e-9), (y1 - y0).max(1e-9));
            let k = self.f("c16_perspective.depth") / 100.0;
            let dir = self.c("c16_perspective.dir");
            let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
            let proj = |p: (f64, f64)| {
                let u = match dir {
                    0 => (p.0 - x0) / w,
                    1 => (x1 - p.0) / w,
                    2 => (p.1 - y0) / h,
                    _ => (y1 - p.1) / h,
                };
                let s = 1.0 / (1.0 + k * u);
                match dir {
                    0 | 1 => {
                        // Along: the integral of the scale keeps it monotone.
                        let along = if k > 0.0 { (1.0 + k * u).ln() / k } else { u } * w;
                        let x = if dir == 0 { x0 + along } else { x1 - along };
                        (x, cy + (p.1 - cy) * s)
                    }
                    _ => {
                        let along = if k > 0.0 { (1.0 + k * u).ln() / k } else { u } * h;
                        let y = if dir == 2 { y0 + along } else { y1 - along };
                        (cx + (p.0 - cx) * s, y)
                    }
                }
            };
            for s in segs.iter_mut() {
                s.a = proj(s.a);
                s.b = proj(s.b);
            }
        }
        if self.on(21) {
            let (x0, y0, x1, y1) = bbox(segs);
            let c = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
            let (sx, sy) = (
                self.f("c21_transform.sx") / 100.0 * if self.b("c21_transform.flip_h") { -1.0 } else { 1.0 },
                self.f("c21_transform.sy") / 100.0 * if self.b("c21_transform.flip_v") { -1.0 } else { 1.0 },
            );
            let a = self.f("c21_transform.rotate");
            let t = |p: (f64, f64)| rot((c.0 + (p.0 - c.0) * sx, c.1 + (p.1 - c.1) * sy), c, a);
            for s in segs.iter_mut() {
                s.a = t(s.a);
                s.b = t(s.b);
            }
        }
        if self.on(17) {
            let n = self.f("c17_layers.copies").round().clamp(1.0, 16.0) as u32;
            let (dx, dy) = (self.f("c17_layers.dx"), self.f("c17_layers.dy"));
            let base = segs.clone();
            for k in 1..=n {
                let (ox, oy) = (dx * f64::from(k), dy * f64::from(k));
                segs.extend(base.iter().map(|s| Seg {
                    a: (s.a.0 + ox, s.a.1 + oy),
                    b: (s.b.0 + ox, s.b.1 + oy),
                    who: Who { copy: k, ..s.who },
                    fill: s.fill,
                }));
            }
        }
    }
}

/// The drawing on the box's grid: cells (column-major per row) holding the index of the stroke owner + 1 (0: empty).
struct Raster {
    cols: usize,
    rows: usize,
    cell: Vec<u32>,
    owners: Vec<Who>,
}

impl Raster {
    fn at(&self, c: usize, r: usize) -> u32 {
        self.cell[r * self.cols + c]
    }
}

struct TextArt {
    cfg: Cfg,
    layout: Arc<Layout>,
    raster: OnceLock<Result<Arc<Raster>, TransformError>>,
}

impl TextArt {
    /// Grid steps per raster column (1 unless the box has more than [`COL_CAP`] steps).
    fn per_col(f: &Frame) -> u64 {
        f.steps().div_ceil(COL_CAP).max(1)
    }

    /// Font units → raster (columns, rows) for frame `f`, and the raster's size (only as wide as the drawing).
    fn mapping(&self, f: &Frame, l: &Layout) -> (f64, f64, f64, f64, usize, usize) {
        let pen = self.cfg.pen / 2.0;
        let (x0, y0, x1, y1) =
            l.segs.iter().flat_map(|g| [g.a, g.b]).fold((f64::MAX, f64::MAX, f64::MIN, f64::MIN), |b, p| {
                (b.0.min(p.0), b.1.min(p.1), b.2.max(p.0), b.3.max(p.1))
            });
        let (x0, y0, x1, y1) = (x0 - pen, y0 - pen, x1 + pen, y1 + pen);
        let (w, h) = ((x1 - x0).max(1e-9), (y1 - y0).max(1e-9));
        let k = Self::per_col(f);
        let cols = f.steps().div_ceil(k) as usize;
        let rows = f.rows() as usize;
        // A row's width in raster columns.
        let aspect = self.cfg.aspect / k as f64;
        let (rx, ry) = match self.cfg.fit {
            0 => (cols as f64 / w, rows as f64 / h),
            2 => {
                let ry = self.cfg.rows / 6.0;
                (ry * aspect, ry)
            }
            _ => {
                let ry = (rows as f64 / h).min(cols as f64 / (w * aspect));
                (ry * aspect, ry)
            }
        };
        let cols = cols.min((w * rx).ceil() as usize + 1);
        // Grid origin: the drawing's left edge at the box's start, centred
        // across keys (from the bottom for a fixed height that overflows).
        let ox = -x0 * rx;
        let used = h * ry;
        let oy = if used <= rows as f64 { (rows as f64 - used) / 2.0 - y0 * ry } else { -y0 * ry };
        (rx, ry, ox, oy, cols, rows)
    }

    fn raster(&self, f: &Frame) -> Result<Arc<Raster>, TransformError> {
        self.raster.get_or_init(|| self.draw_raster(f).map(Arc::new)).clone()
    }

    fn draw_raster(&self, f: &Frame) -> Result<Raster, TransformError> {
        let l = self.layout.clone();
        let map = if l.segs.is_empty() { (1.0, 1.0, 0.0, 0.0, 0, 0) } else { self.mapping(f, &l) };
        paint(&self.cfg, &l, map)
    }
}

/// The layout rasterized with the mapping (scale, origin, size).
fn paint(
    cfg: &Cfg, l: &Layout, (rx, ry, ox, oy, cols, rows): (f64, f64, f64, f64, usize, usize),
) -> Result<Raster, TransformError> {
    {
        if (cols as u64).saturating_mul(rows as u64) > CELL_CAP {
            return Err(TransformError::Invalid(format!(
                "The box is {} grid steps × {} rows: more than {} cells. Use a coarser resolution or a smaller box.",
                group_digits(cols as u64),
                group_digits(rows as u64),
                group_digits(CELL_CAP)
            )));
        }
        let mut owners: Vec<Who> = Vec::new();
        let mut ids: FastMap<Who, u32> = FastMap::default();
        let mut id_of = |w: Who| {
            *ids.entry(w).or_insert_with(|| {
                owners.push(w);
                owners.len() as u32
            })
        };
        let n = cols * rows;
        let mut filled = vec![0u32; n];
        let mut skeleton = vec![0u32; n];
        let to_grid = |p: (f64, f64)| (ox + p.0 * rx, oy + p.1 * ry);
        // Copies behind: drawn first, the front copy (0) last wins.
        let mut segs: Vec<&Seg> = l.segs.iter().collect();
        segs.sort_by_key(|s| std::cmp::Reverse(s.who.copy));
        let area_on = cfg.on(1) || cfg.on(2) || !cfg.on(3);
        let outline = cfg.font.outline();
        // An installed font's outlines are filled per copy, right after the
        // copy's strokes (copies behind first, so the front one wins).
        let mut crossings: Vec<Vec<(f64, i32, u32)>> = Vec::new();
        for (si, s) in segs.iter().enumerate() {
            let id = id_of(s.who);
            let (ga, gb) = (to_grid(s.a), to_grid(s.b));
            // The outline itself: every cell it passes through.
            let r = if s.fill { 0.0 } else { cfg.pen / 2.0 };
            if area_on && s.fill && ga.1 != gb.1 {
                if crossings.is_empty() {
                    crossings = vec![Vec::new(); rows];
                }
                let (lo, hi, dir) = if ga.1 < gb.1 { (ga, gb, 1) } else { (gb, ga, -1) };
                // rows whose centre is in [lo, hi)
                let r0 = (lo.1 - 0.5).ceil().max(0.0) as usize;
                let r1 = ((hi.1 - 0.5).ceil().max(0.0) as usize).min(rows);
                for (row, xs) in crossings.iter_mut().enumerate().take(r1).skip(r0) {
                    let yc = row as f64 + 0.5;
                    let x = lo.0 + (yc - lo.1) * (hi.0 - lo.0) / (hi.1 - lo.1);
                    xs.push((x, dir, id));
                }
            }
            if area_on {
                // (half a cell around an outline: the test below decides)
                let (rxr, ryr) = if s.fill { (0.5, 0.5) } else { (r * rx, r * ry) };
                let c0 = (ga.0.min(gb.0) - rxr).floor().max(0.0) as usize;
                let c1 = ((ga.0.max(gb.0) + rxr).ceil().max(0.0) as usize).min(cols);
                let r0 = (ga.1.min(gb.1) - ryr).floor().max(0.0) as usize;
                let r1 = ((ga.1.max(gb.1) + ryr).ceil().max(0.0) as usize).min(rows);
                let (dx, dy) = (s.b.0 - s.a.0, s.b.1 - s.a.1);
                let len2 = dx * dx + dy * dy;
                // A cell is drawn when the pen touches it (its rectangle,
                // measured from the stroke's point nearest its centre), so
                // a coarse grid keeps thin strokes.
                let (hw, hh) = (0.5 / rx, 0.5 / ry);
                for row in r0..r1 {
                    let y = (row as f64 + 0.5 - oy) / ry;
                    for col in c0..c1 {
                        let x = (col as f64 + 0.5 - ox) / rx;
                        let t = if len2 > 0.0 {
                            (((x - s.a.0) * dx + (y - s.a.1) * dy) / len2).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        let (px, py) =
                            (((s.a.0 + dx * t - x).abs() - hw).max(0.0), ((s.a.1 + dy * t - y).abs() - hh).max(0.0));
                        if px * px + py * py <= r * r {
                            filled[row * cols + col] = id;
                        }
                    }
                }
            }
            if cfg.on(3) {
                let len = (gb.0 - ga.0).abs().max((gb.1 - ga.1).abs());
                let k = (len * 2.0).ceil().max(1.0) as usize;
                for i in 0..=k {
                    let t = i as f64 / k as f64;
                    let (x, y) = (ga.0 + (gb.0 - ga.0) * t, ga.1 + (gb.1 - ga.1) * t);
                    if x >= 0.0 && y >= 0.0 && (x as usize) < cols && (y as usize) < rows {
                        skeleton[(y as usize) * cols + x as usize] = id;
                    }
                }
            }
            let copy_ends = segs.get(si + 1).is_none_or(|t| t.who.copy != s.who.copy);
            if copy_ends && !crossings.is_empty() {
                fill_nonzero(&mut crossings, &mut filled, cols);
                crossings.clear();
            }
        }
        if cfg.on(2) && !outline {
            // Enclosed empty areas (not reached from the grid's border,
            // 4-connected) take the owner of the stroke to their left.
            let mut outside = vec![false; n];
            let mut stack: Vec<usize> = Vec::new();
            for row in 0..rows {
                for col in 0..cols {
                    if (row == 0 || col == 0 || row + 1 == rows || col + 1 == cols) && filled[row * cols + col] == 0 {
                        outside[row * cols + col] = true;
                        stack.push(row * cols + col);
                    }
                }
            }
            while let Some(i) = stack.pop() {
                let (row, col) = (i / cols, i % cols);
                let mut go = |j: usize| {
                    if filled[j] == 0 && !outside[j] {
                        outside[j] = true;
                        stack.push(j);
                    }
                };
                if col > 0 {
                    go(i - 1);
                }
                if col + 1 < cols {
                    go(i + 1);
                }
                if row > 0 {
                    go(i - cols);
                }
                if row + 1 < rows {
                    go(i + cols);
                }
            }
            for row in 0..rows {
                let mut last = 0u32;
                for col in 0..cols {
                    let i = row * cols + col;
                    if filled[i] != 0 {
                        last = filled[i];
                    } else if !outside[i] && last != 0 {
                        filled[i] = last;
                    }
                }
            }
        }
        // What is drawn: the area (stroked, filled with c02), its edge with
        // c01, the skeleton with c03 (alone it replaces the area).
        let mut cell = vec![0u32; n];
        for i in 0..n {
            let (row, col) = (i / cols, i % cols);
            let shown = filled[i] != 0
                && area_on
                && (!cfg.on(1) || {
                    let empty = |c: isize, r: isize| {
                        c < 0
                            || r < 0
                            || c >= cols as isize
                            || r >= rows as isize
                            || filled[r as usize * cols + c as usize] == 0
                    };
                    let (c, r) = (col as isize, row as isize);
                    empty(c - 1, r) || empty(c + 1, r) || empty(c, r - 1) || empty(c, r + 1)
                });
            cell[i] = if shown { filled[i] } else { skeleton[i] };
        }
        if cfg.on(4) {
            let (bc, br) = (
                cfg.f("c04_bold.cols").round().clamp(0.0, 32.0) as isize,
                cfg.f("c04_bold.rows").round().clamp(0.0, 32.0) as isize,
            );
            let mut out = cell.clone();
            for row in 0..rows as isize {
                for col in 0..cols as isize {
                    if out[row as usize * cols + col as usize] != 0 {
                        continue;
                    }
                    'find: for dr in -br..=br {
                        for dc in -bc..=bc {
                            let (r, c) = (row + dr, col + dc);
                            if r >= 0 && c >= 0 && r < rows as isize && c < cols as isize {
                                let v = cell[r as usize * cols + c as usize];
                                if v != 0 {
                                    out[row as usize * cols + col as usize] = v;
                                    break 'find;
                                }
                            }
                        }
                    }
                }
            }
            cell = out;
        }
        if cfg.on(18) {
            let tw = cfg.f("c18_mosaic.cols").round().clamp(1.0, 256.0) as usize;
            let th = cfg.f("c18_mosaic.rows").round().clamp(1.0, 128.0) as usize;
            let gap = cfg.f("c18_mosaic.gap").round().clamp(0.0, 16.0) as usize;
            let keep = cfg.f("c18_mosaic.keep") / 100.0;
            for row in 0..rows {
                for col in 0..cols {
                    let (ti, tj) = (col / tw, row / th);
                    let kept = Rng::new(hash(&[cfg.seed, 0x7105, ti as u64, tj as u64])).unit() < keep;
                    let in_gap = col % tw >= tw.saturating_sub(gap) || row % th >= th.saturating_sub(gap);
                    if !kept || in_gap {
                        cell[row * cols + col] = 0;
                    }
                }
            }
        }
        Ok(Raster { cols, rows, cell, owners })
    }
}

impl TextArt {
    /// The brush of an owner at (col, row).
    fn brush(&self, f: &Frame, ras: &Raster, id: u32, col: usize, row: usize) -> Brush {
        let cfg = &self.cfg;
        let who = ras.owners[(id - 1) as usize];
        let mut b = f.brush;
        let mut sub = i64::from(b.sub);
        if cfg.on(17) && who.copy > 0 {
            let fade = (cfg.f("c17_layers.fade") / 100.0).powi(who.copy as i32);
            b.vel = (f64::from(b.vel) * fade).round().clamp(1.0, 127.0) as u8;
            sub += i64::from(who.copy) * cfg.f("c17_layers.sub").round() as i64;
        }
        if cfg.on(20) && !cfg.palette.is_empty() {
            let band = cfg.f("c20_palette.band").round().max(1.0) as usize;
            let k = match cfg.c("c20_palette.by") {
                0 => who.letter as usize,
                1 => who.word as usize,
                2 => who.line as usize,
                3 => row / band,
                4 => col / band,
                _ => who.copy as usize,
            };
            sub += cfg.palette[k % cfg.palette.len()];
        }
        b.sub = sub.clamp(0, 4095) as u32;
        b
    }
}

impl Shapes for TextArt {
    fn note(&self) -> Option<String> {
        self.cfg.font.substituted.clone()
    }

    fn draw(&self, f: &Frame, pen: &mut dyn Draw) -> bool {
        let Ok(ras) = self.raster(f) else {
            return true;
        };
        let cfg = &self.cfg;
        // c19: each cell's distance to the nearest empty cell (chessboard).
        let dist = cfg.on(19).then(|| {
            let (cols, rows) = (ras.cols, ras.rows);
            let mut d = vec![0u32; cols * rows];
            let big = u32::MAX / 2;
            for (i, v) in d.iter_mut().enumerate() {
                *v = if ras.cell[i] != 0 { big } else { 0 };
            }
            // Two passes of the chamfer distance (all 8 neighbours cost 1).
            let at = |d: &Vec<u32>, c: isize, r: isize| {
                if c < 0 || r < 0 || c >= cols as isize || r >= rows as isize {
                    0
                } else {
                    d[r as usize * cols + c as usize]
                }
            };
            for r in 0..rows as isize {
                for c in 0..cols as isize {
                    let i = r as usize * cols + c as usize;
                    if d[i] == 0 {
                        continue;
                    }
                    let m = at(&d, c - 1, r).min(at(&d, c, r - 1)).min(at(&d, c - 1, r - 1)).min(at(&d, c + 1, r - 1));
                    d[i] = d[i].min(m.saturating_add(1));
                }
            }
            for r in (0..rows as isize).rev() {
                for c in (0..cols as isize).rev() {
                    let i = r as usize * cols + c as usize;
                    if d[i] == 0 {
                        continue;
                    }
                    let m = at(&d, c + 1, r).min(at(&d, c, r + 1)).min(at(&d, c + 1, r + 1)).min(at(&d, c - 1, r + 1));
                    d[i] = d[i].min(m.saturating_add(1));
                }
            }
            d
        });
        let dmax = dist.as_ref().map_or(1, |d| d.iter().copied().max().unwrap_or(1).max(1));
        let min_gate = cfg.f("c19_gate_width.min") / 100.0;
        for row in 0..ras.rows {
            let mut col = 0;
            while col < ras.cols {
                let id = ras.at(col, row);
                if id == 0 {
                    col += 1;
                    continue;
                }
                let b = self.brush(f, &ras, id, col, row);
                let start = col;
                let mut wmax = 0u32;
                while col < ras.cols && ras.at(col, row) != 0 && self.brush(f, &ras, ras.at(col, row), col, row) == b {
                    if let Some(d) = &dist {
                        wmax = wmax.max(d[row * ras.cols + col]);
                    }
                    col += 1;
                }
                let mut b = b;
                if dist.is_some() {
                    let share = f64::from(wmax) / f64::from(dmax);
                    b.gate = (b.gate * (min_gate + (1.0 - min_gate) * share)).max(0.01);
                }
                let span = f.step.saturating_mul(Self::per_col(f));
                let x0 = (f.t0.saturating_add((start as u64).saturating_mul(span))).min(f.t1) as f64;
                let x1 = (f.t0.saturating_add((col as u64).saturating_mul(span))).min(f.t1) as f64;
                if x1 > x0 && !pen.note(x0, x1, i64::from(f.lo) + row as i64, b) {
                    return false;
                }
            }
        }
        true
    }

    fn bound(&self, f: &Frame) -> u64 {
        match self.raster(f) {
            Ok(r) => (r.cols as u64).saturating_mul(r.rows as u64),
            Err(_) => 0,
        }
    }

    fn source(&self, _src: &super::super::source::Source, f: &Frame) -> Result<(), TransformError> {
        self.raster(f).map(|_| ())
    }
}

/// The font picker's live preview: `text` drawn with the base settings (filled letters, no functions) in `font`, a
/// capital `rows` rows high; cells row by row, row 0 at the bottom, at most `max_cols` wide.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preview {
    pub cols: usize,
    pub rows: usize,
    pub cells: Vec<bool>,
}

/// Draws a [`Preview`] (the same layout and raster code as the tool).
pub fn preview(text: &str, font: GlyphSet, rows: usize, max_cols: usize) -> Result<Preview, TransformError> {
    let cfg = Cfg {
        text: text.to_owned(),
        fit: 2,
        rows: rows.clamp(3, 128) as f64,
        aspect: 1.0,
        pen: 1.0,
        tracking: 0.0,
        on: [false; 21],
        p: FastMap::default(),
        flags: FastMap::default(),
        choices: FastMap::default(),
        formula: None,
        palette: Vec::new(),
        seed: 0,
        font: Arc::new(font),
    };
    let l = cfg.layout()?;
    if l.segs.is_empty() {
        return Ok(Preview { cols: 0, rows: 0, cells: Vec::new() });
    }
    let pen = cfg.pen / 2.0;
    let (x0, y0, x1, y1) =
        l.segs.iter().flat_map(|g| [g.a, g.b]).fold((f64::MAX, f64::MAX, f64::MIN, f64::MIN), |b, p| {
            (b.0.min(p.0), b.1.min(p.1), b.2.max(p.0), b.3.max(p.1))
        });
    let (x0, y0, x1, y1) = (x0 - pen, y0 - pen, x1 + pen, y1 + pen);
    let r = cfg.rows / 6.0;
    let cols = (((x1 - x0) * r).ceil() as usize + 1).min(max_cols.max(1));
    let nrows = ((y1 - y0) * r).ceil() as usize + 1;
    let ras = paint(&cfg, &l, (r, r, -x0 * r, -y0 * r, cols, nrows))?;
    Ok(Preview { cols: ras.cols, rows: ras.rows, cells: ras.cell.iter().map(|&c| c != 0).collect() })
}

/// Fills, row by row, the cells whose centre the closed outlines wind around (nonzero rule, as fonts are drawn); a run
/// takes the owner of the outline where it starts. Each row's crossings are emptied.
fn fill_nonzero(crossings: &mut [Vec<(f64, i32, u32)>], filled: &mut [u32], cols: usize) {
    for (row, xs) in crossings.iter_mut().enumerate() {
        if xs.is_empty() {
            continue;
        }
        xs.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut wind = 0i32;
        let mut owner = 0u32;
        for k in 0..xs.len() {
            let before = wind;
            wind += xs[k].1;
            if before == 0 && wind != 0 {
                owner = xs[k].2;
            }
            if wind != 0 && k + 1 < xs.len() {
                // columns whose centre is in [x_k, x_k+1)
                let c0 = ((xs[k].0 - 0.5).ceil().max(0.0) as usize).min(cols);
                let c1 = ((xs[k + 1].0 - 0.5).ceil().max(0.0) as usize).min(cols);
                for cell in &mut filled[row * cols + c0..row * cols + c1.max(c0)] {
                    *cell = owner;
                }
            }
        }
        xs.clear();
    }
}

fn text_build(p: &Params, b: &BuildCtx) -> Result<Box<dyn Kernel>, TransformError> {
    let mut on = [false; 21];
    for (k, (id, _, _)) in FUNCTIONS.iter().enumerate() {
        on[k] = p.flag(id);
    }
    let mut floats = FastMap::default();
    let mut flags = FastMap::default();
    let mut choices = FastMap::default();
    for s in p.specs {
        match s.kind {
            ParamKind::Float { .. } => {
                floats.insert(s.key, p.float(s.key));
            }
            ParamKind::Int { .. } => {
                floats.insert(s.key, p.int(s.key) as f64);
            }
            ParamKind::Bool => {
                flags.insert(s.key, p.flag(s.key));
            }
            ParamKind::Choice(_) => {
                choices.insert(s.key, p.choice(s.key));
            }
            _ => {}
        }
    }
    let formula = if on[10] && p.choice("c11_path.shape") == 2 {
        Some(
            Expr::parse_vars(&p.text("c11_path.formula"), &["x"])
                .map_err(|e| TransformError::Invalid(format!("y(x): {e}.")))?,
        )
    } else {
        None
    };
    let cfg = Cfg {
        text: p.text("text.text"),
        fit: p.choice("text.fit").min(FITS.len() - 1),
        rows: p.int("text.rows").clamp(3, 128) as f64,
        aspect: p.float("text.aspect").clamp(0.1, 16.0),
        pen: p.float("text.pen").clamp(0.2, 4.0),
        tracking: p.float("text.tracking"),
        on,
        p: floats,
        flags,
        choices,
        formula,
        palette: p.list("c20_palette.subs"),
        seed: p.seed("gen.seed"),
        font: Arc::new(GlyphSet::resolve(&p.text("text.font"), &p.text("text.text"))),
    };
    let layout = Arc::new(cfg.layout()?);
    let t = TextArt { cfg, layout, raster: OnceLock::new() };
    let f = Frame::of(p, b.ctx, b.stats);
    t.raster(&f)?;
    super::kernel(p, b, t)
}
