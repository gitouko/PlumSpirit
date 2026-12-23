//! V13-TEXT-FONT: presets made before the Font setting existed (no `text.font`, or an empty one) make exactly the notes
//! v1.2 made. The digest below was computed with the v1.2 Text MIDI Art source (git b2df8d7, before the font picker)
//! over the same matrix of settings.

mod v12_support;
use plumspirit_engine::transform::param::ParamValue;
use v12_support::*;

const ID: &str = "gen.text";

/// FNV-1a 64 over every case's sorted notes.
const V12_DIGEST: u64 = 0x80f7_d8ac_16b7_7826;

fn cases() -> Vec<Vec<(&'static str, ParamValue)>> {
    let texts = ["Hi\\nOK", "The quick brown fox, 0123!?", "abc xyz\\nline two", "ÅÉ ñ € ~"];
    let mut v: Vec<Vec<(&'static str, ParamValue)>> = Vec::new();
    for t in texts {
        v.push(vec![("text.text", text(t))]);
    }
    let funcs = [
        "c01_outline", "c02_filled", "c03_skeleton", "c04_bold", "c05_italic", "c06_under_over", "c07_strike",
        "c08_tracking", "c09_words", "c10_lines", "c11_path", "c12_arc", "c13_rotate", "c14_scale", "c15_wave",
        "c16_perspective", "c17_layers", "c18_mosaic", "c19_gate_width", "c20_palette", "c21_transform",
    ];
    for f in funcs {
        v.push(vec![("text.text", text("Ab Cd\\nEf")), (f, on())]);
    }
    v.push(vec![("c02_filled", on()), ("c04_bold", on())]);
    v.push(vec![("c01_outline", on()), ("c02_filled", on())]);
    v.push(vec![("c03_skeleton", on()), ("c02_filled", on())]);
    v.push(vec![("c11_path", on()), ("c11_path.shape", ch(2))]);
    v.push(vec![("c12_arc", on()), ("c13_rotate", on()), ("c13_rotate.random", fl(20.0))]);
    v.push(vec![("c17_layers", on()), ("c20_palette", on()), ("c20_palette.by", ch(5))]);
    v.push(vec![("c06_under_over", on()), ("c06_under_over.over", on()), ("c07_strike", on())]);
    v.push(vec![("c09_words", on()), ("c10_lines", on()), ("c10_lines.align", ch(2))]);
    for fit in 0..3 {
        v.push(vec![("text.fit", ch(fit))]);
    }
    v.push(vec![("text.pen", fl(0.3))]);
    v.push(vec![("text.pen", fl(2.5))]);
    v.push(vec![("text.tracking", fl(-1.0))]);
    v.push(vec![("text.tracking", fl(5.0))]);
    v.push(vec![("text.aspect", fl(2.5))]);
    v.push(vec![("text.fit", ch(2)), ("text.rows", int(40))]);
    v
}

fn fnv(h: &mut u64, v: u64) {
    for b in v.to_le_bytes() {
        *h ^= u64::from(b);
        *h = h.wrapping_mul(0x100_0000_01b3);
    }
}

fn digest(extra: &[(&'static str, ParamValue)]) -> (u64, Vec<u64>) {
    let mut all = 0xcbf2_9ce4_8422_2325u64;
    let mut each = Vec::new();
    for case in cases() {
        let mut set = vec![("gen.length", int(15_360)), ("gen.step", ch(6))];
        set.extend(case);
        set.extend(extra.iter().cloned());
        let notes = run(&doc(&[]), ID, &values(ID, &set)).unwrap();
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        fnv(&mut h, notes.len() as u64);
        for n in &notes {
            for x in [n.0, n.1, u64::from(n.2), u64::from(n.3), u64::from(n.4), u64::from(n.5)] {
                fnv(&mut h, x);
            }
        }
        fnv(&mut all, h);
        each.push(h);
    }
    (all, each)
}

#[test]
fn presets_without_a_font_make_the_v12_notes() {
    let (all, each) = digest(&[]);
    assert_eq!(all, V12_DIGEST, "digest {all:#x}; cases {each:x?}");
    // An empty Font, or the built-in font's name, is the same font.
    for v in ["", "PlumSpirit Line", "  plumspirit line "] {
        let (d, each) = digest(&[("text.font", text(v))]);
        assert_eq!(d, V12_DIGEST, "font {v:?}: {each:x?}");
    }
}
