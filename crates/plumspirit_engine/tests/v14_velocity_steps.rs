//! v1.4 parity S17 (contract §014): Spiderweb's velocity pane − / + buttons (`window/velocity_step.py`: every selected
//! note 1 quieter / louder, stopping at 1 / 127) as Note Properties' "Change velocity".

mod v12_support;
use plumspirit_engine::transform::param::ParamValue;
use v12_support::*;

#[test]
fn change_velocity_steps_every_note_and_stops_at_the_ends() {
    let n = [rec(0, 10, 60, 1), rec(10, 10, 61, 64), rec(20, 10, 62, 127)];
    let go = |by: i64| -> Vec<u8> {
        let ps = values("note_props", &[("velby.on", ParamValue::Bool(true)), ("velby", ParamValue::Int(by))]);
        let mut v = run(&doc(&n), "note_props", &ps).unwrap();
        v.sort_unstable();
        v.iter().map(|x| x.3).collect()
    };
    assert_eq!(go(1), vec![2, 65, 127]);
    assert_eq!(go(-1), vec![1, 63, 126]);
    assert_eq!(go(100), vec![101, 127, 127]);
}
