//! v1.4 parity S25: Liquify Colors (`liquify_colors`) — Spiderweb's Recolour Liquify on the notes: a brush stroke
//! pushes the Subchannel colors around; notes never move.

mod v12_support;
use plumspirit_engine::model::PlumDocument;
use plumspirit_engine::transform::param::ParamValue;
use plumspirit_engine::transform::registry::BuildCtx;
use plumspirit_engine::transform::run::collect_in;
use plumspirit_engine::transform::{Ctx, Limits, Stroke, StrokePoint, TrackScope, definition, run_kernel, tool};
use std::sync::Arc;
use v12_support::*;

const ID: &str = "liquify_colors";

/// Keys 60 – 71, 16 notes of 120 ticks each from 0 to 1,920: the left half on Subchannel 0, the right half on 1.
fn halves() -> PlumDocument {
    let mut v = Vec::new();
    for k in 60..72u8 {
        for i in 0..16u64 {
            let mut r = rec(i * 120, 120, k, 100);
            r.sub = plumspirit_engine::model::SubchannelId(u32::from(i >= 8));
            v.push(r);
        }
    }
    doc_subs(&v, 2)
}

fn go(d: &PlumDocument, set: &[(&str, ParamValue)], stroke: &[(u64, f64)]) -> (Notes, Option<String>) {
    let t = tool(ID).unwrap();
    let ps = values(ID, set);
    let sc = [TrackScope { index: 0, all: false, content: None }];
    let mut ctx = Ctx::simple(960);
    if !stroke.is_empty() {
        ctx.stroke = Some(Arc::new(Stroke {
            points: stroke
                .iter()
                .enumerate()
                .map(|(i, &(tick, pitch))| StrokePoint { tick, pitch, t: i as f64 * 0.01 })
                .collect(),
        }));
    }
    let src = collect_in(t, d, &sc, &ps, 1 << 24, Some(&ctx)).unwrap();
    let b = BuildCtx { ctx: &ctx, stats: &src.stats, tracks: &src.tracks };
    let k = t.kernel(&ps, &b).unwrap();
    let r = run_kernel(k.as_ref(), &src, t.boundary(&ps), &Limits::preview(Some(1 << 30)), None).unwrap();
    let mut v: Notes = r.notes.iter().map(|n| (n.start, n.dur, n.pitch, n.vel, n.sub, n.group)).collect();
    v.sort_unstable();
    (v, r.message.clone())
}

/// A straight drag from `(a, key)` to `(b, key)` in 40 samples.
fn drag(a: u64, b: u64, key: f64) -> Vec<(u64, f64)> {
    (0..=40).map(|i| (a + (b - a) * i / 40, key)).collect()
}

#[test]
fn push_carries_the_colors_along_the_brush_and_nothing_moves() {
    let d = halves();
    let def = definition::find(ID).unwrap();
    assert_eq!(def.functions.iter().filter(|f| !f.mandatory).count(), 8);
    let (before, msg) = go(&d, &[], &[]);
    assert!(msg.unwrap().ends_with('.'), "no stroke: a sentence");
    let zeros = |v: &Notes| v.iter().filter(|n| n.4 == 0).count();
    assert_eq!(zeros(&before), 96);
    let set = [("radius_keys", ParamValue::Float(3.0)), ("radius_beats", ParamValue::Float(0.4))];
    let (pushed, _) = go(&d, &set, &drag(400, 1500, 66.0));
    // Same notes (start, length, key, velocity), only the colors change.
    let shape = |v: &Notes| v.iter().map(|n| (n.0, n.1, n.2, n.3)).collect::<Vec<_>>();
    assert_eq!(shape(&pushed), shape(&before));
    // The left color is carried to the right along key 66.
    assert!(zeros(&pushed) > zeros(&before), "{}", zeros(&pushed));
    let right_66 = pushed.iter().filter(|n| n.2 == 66 && (1000..1400).contains(&n.0)).filter(|n| n.4 == 0).count();
    assert!(right_66 > 0);
    // Keys far from the brush keep their colors.
    for k in [60u8, 71] {
        let a: Vec<u32> = before.iter().filter(|n| n.2 == k).map(|n| n.4).collect();
        let b: Vec<u32> = pushed.iter().filter(|n| n.2 == k).map(|n| n.4).collect();
        assert_eq!(a, b, "key {k}");
    }
}

#[test]
fn twirl_pinch_and_bulge_bend_the_colors_round_the_brush() {
    let d = halves();
    let (before, _) = go(&d, &[], &[]);
    // The brush held on the border of the two halves.
    let here: Vec<(u64, f64)> = (0..30).map(|_| (960, 66.0)).collect();
    let set = |f: &'static str| {
        vec![
            (f, ParamValue::Bool(true)),
            ("radius_keys", ParamValue::Float(4.0)),
            ("radius_beats", ParamValue::Float(0.6)),
        ]
    };
    let (tw, _) = go(&d, &set("n02"), &here);
    assert_ne!(tw, before, "a twirl turns the border");
    // Pinch and Bulge round a center on the border change nothing (the
    // border runs through it); held left of the border they move it.
    let left: Vec<(u64, f64)> = (0..30).map(|_| (780, 66.0)).collect();
    let strong = |f: &'static str| {
        let mut v = set(f);
        v.push(("n03.amount", ParamValue::Float(20.0)));
        v
    };
    let (pi, _) = go(&d, &strong("n03"), &left);
    let (bu, _) = go(&d, &strong("n04"), &left);
    assert_ne!(pi, before);
    assert_ne!(bu, before);
    assert_ne!(pi, bu);
    let zeros = |v: &Notes| v.iter().filter(|n| n.4 == 0).count();
    // Bulge swells the left color out (more 0s); Pinch draws the right one in.
    assert!(zeros(&bu) > zeros(&before), "{} {}", zeros(&bu), zeros(&before));
    assert!(zeros(&pi) < zeros(&before), "{} {}", zeros(&pi), zeros(&before));
    // Clockwise turns the other way.
    let mut cw = set("n02");
    cw.push(("n02.clockwise", ParamValue::Bool(true)));
    assert_ne!(go(&d, &cw, &here).0, tw);
}

/// v1.4 P46 (Spiderweb 1.8.3 `liquify.dab`, `mask_dab`): a session of drags made again together. A Push drag carries
/// Subchannel 0 into the right half; a Restore drag at full pressure over the same spots after it brings the colors
/// back; Freeze painted first keeps a Push off the frozen rows.
#[test]
fn restore_and_freeze_work_on_the_drags_before_them() {
    use plumspirit_engine::transform::StrokePoint;
    let d = halves();
    let (before, _) = go(&d, &[], &[]);
    let zeros = |v: &Notes| v.iter().filter(|n| n.4 == 0).count();
    let header = |set: &[(&str, ParamValue)]| -> Vec<StrokePoint> {
        plumspirit_engine::transform::tools::liquify::drag_header(&values(ID, set))
    };
    let pts = |v: &[(u64, f64)]| -> Vec<StrokePoint> {
        v.iter().enumerate().map(|(i, &(tick, pitch))| StrokePoint { tick, pitch, t: i as f64 }).collect()
    };
    let size = [("radius_keys", ParamValue::Float(3.0)), ("radius_beats", ParamValue::Float(0.5))];
    let run_session = |parts: Vec<Vec<StrokePoint>>| -> Notes {
        let all: Vec<StrokePoint> = parts.concat();
        let t = tool(ID).unwrap();
        let ps = values(ID, &size);
        let sc = [TrackScope { index: 0, all: false, content: None }];
        let mut ctx = Ctx::simple(960);
        ctx.stroke = Some(Arc::new(Stroke { points: all }));
        let src = collect_in(t, &d, &sc, &ps, 1 << 24, Some(&ctx)).unwrap();
        let b = BuildCtx { ctx: &ctx, stats: &src.stats, tracks: &src.tracks };
        let k = t.kernel(&ps, &b).unwrap();
        let r = run_kernel(k.as_ref(), &src, t.boundary(&ps), &Limits::preview(Some(1 << 30)), None).unwrap();
        let mut v: Notes = r.notes.iter().map(|n| (n.start, n.dur, n.pitch, n.vel, n.sub, n.group)).collect();
        v.sort_unstable();
        v
    };
    let push = drag(700, 1100, 66.0);
    let mut push_set = size.to_vec();
    push_set.push(("n01", ParamValue::Bool(true)));
    let pushed = run_session(vec![header(&push_set), pts(&push)]);
    assert!(zeros(&pushed) > zeros(&before), "the push carries Subchannel 0 right");
    // (a bigger brush: Restore fades toward its rim, as upstream's weight)
    let mut restore = vec![("radius_keys", ParamValue::Float(8.0)), ("radius_beats", ParamValue::Float(1.5))];
    restore.push(("n05", ParamValue::Bool(true)));
    restore.push(("pressure", ParamValue::Float(100.0)));
    let back = drag(500, 1300, 66.0);
    let mut parts = vec![header(&push_set), pts(&push)];
    for _ in 0..8 {
        parts.push(header(&restore));
        parts.push(pts(&back));
    }
    let restored = run_session(parts);
    assert_eq!(zeros(&restored), zeros(&before), "Restore brings every color back");
    let mut freeze = size.to_vec();
    freeze.push(("n07", ParamValue::Bool(true)));
    freeze.push(("pressure", ParamValue::Float(100.0)));
    let frozen = run_session(vec![header(&freeze), pts(&back), header(&push_set), pts(&push)]);
    assert!(zeros(&frozen) < zeros(&pushed), "frozen spots move less");
    // (notes never move)
    let spans = |v: &Notes| v.iter().map(|n| (n.0, n.1, n.2)).collect::<Vec<_>>();
    assert_eq!(spans(&frozen), spans(&before));
}
