//! The one command without a time limit (`plugins::command_runtime`) keeps every
//! other safeguard, and no other job inherits it.
use super::*;
use plugins::UNTIMED_PLUGIN as ID;
use plumspirit_engine::history::{History, HistoryLimits};
use plumspirit_engine::model::{Bpm, PlumDocument};
use std::time::Duration;

fn host(limits: Limits, caps: &[Capability]) -> Host {
    let h = Host::new(limits, caps.iter().copied()).unwrap();
    h.set_runtime(RunTime::Unlimited);
    h.lua
        .globals()
        .set(
            "native_pause",
            h.lua
                .create_function(|_, ()| {
                    std::thread::sleep(Duration::from_millis(30));
                    Ok(())
                })
                .unwrap(),
        )
        .unwrap();
    h
}
#[test]
fn unlimited_runtime_scope_and_bounded_zero() {
    assert_eq!(plugins::command_runtime(ID, Some(plugins::UNTIMED_COMMAND)), RunTime::Unlimited);
    for (plugin, command) in
        [("another.plugin", Some(plugins::UNTIMED_COMMAND)), (ID, Some("other-command")), (ID, None)]
    {
        assert_eq!(plugins::command_runtime(plugin, command), RunTime::Inherit);
    }
    let h = host(Limits { time: Duration::from_millis(5), ..Limits::default() }, &[]);
    h.lua
        .globals()
        .set(
            "check_no_deadline",
            h.lua
                .create_function(|lua, ()| {
                    assert_eq!(lua.app_data_ref::<notes::Budget>().unwrap().deadline.load(Ordering::Relaxed), 0);
                    assert!(
                        lua.app_data_ref::<bridge::Session>().unwrap().lease.as_ref().unwrap().deadline().is_none()
                    );
                    Ok(())
                })
                .unwrap(),
        )
        .unwrap();
    h.run("unlimited.lua", "check_no_deadline(); native_pause(); plum.yield()").unwrap();
    h.set_time_limit(Some(Duration::ZERO));
    assert_eq!(h.run("zero.lua", "plum.yield()").unwrap_err().category, Category::TimeLimit);
    h.set_time_limit(None);
    assert_eq!(h.run("bounded.lua", "native_pause(); plum.yield()").unwrap_err().category, Category::TimeLimit);
}
#[test]
fn unlimited_runtime_preserves_memory_instructions_and_cancel() {
    let h = host(Limits { memory: 4 * 1024 * 1024, ..Limits::default() }, &[]);
    assert_eq!(h.run("memory.lua", "return string.rep('x',16*1024*1024)").unwrap_err().category, Category::Memory);
    let h = host(Limits { instructions: Some(u64::from(CHECK_EVERY)), ..Limits::default() }, &[]);
    assert_eq!(h.run("instructions.lua", "while true do end").unwrap_err().category, Category::Budget);
    let h = host(Limits::default(), &[]);
    let cancel = h.cancel_handle();
    let stop = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(30));
        cancel.store(true, Ordering::SeqCst);
    });
    assert_eq!(h.run("cancel.lua", "while true do end").unwrap_err().category, Category::Canceled);
    stop.join().unwrap();
}
#[test]
fn unlimited_runtime_preserves_output_caps_permissions_and_undo() {
    let mut doc = Arc::new(PlumDocument::new_project("Unlimited transaction".into(), Bpm::DEFAULT, 480));
    let mut history = History::new(HistoryLimits::default());
    history.observe_ids(&doc);
    let h = host(
        Limits { time: Duration::from_millis(5), max_output_notes: 2, ..Limits::default() },
        &[Capability::ReadProject, Capability::EditNotes],
    );
    let bind = |h: &Host| h.set_world(Some(World::new(Arc::clone(&doc), history.incarnations().snapshot())));
    bind(&h);
    assert_eq!(
        h.run(
            "output.lua",
            r#"
        native_pause()
        local tx=plum.transaction{}
        tx:insert_notes(plum.project.current():track(1),{start={0,1,2},gate={1,1,1},key={60,64,67},velocity={80,80,80}})
    "#
        )
        .unwrap_err()
        .category,
        Category::Budget
    );
    assert!(h.take_commits().is_none());
    bind(&h);
    assert_eq!(h.run("permission.lua", "plum.transaction{}:add_track{}").unwrap_err().category, Category::Capability);
    assert!(h.take_commits().is_none());
    bind(&h);
    let original = plumspirit_engine::midi::export_to_bytes(&doc).unwrap();
    h.run(
        "undo.lua",
        r#"
        native_pause()
        local tx=plum.transaction{label='Unlimited native transaction'}
        tx:insert_notes(plum.project.current():track(1),{start={0,480},gate={240,240},key={60,67},velocity={80,90}})
        tx:commit()
    "#,
    )
    .unwrap();
    h.take_commits().unwrap().apply(&mut history, &mut doc).unwrap();
    let generated = plumspirit_engine::midi::export_to_bytes(&doc).unwrap();
    assert_ne!(generated, original);
    history.undo(Arc::make_mut(&mut doc)).unwrap().unwrap();
    assert_eq!(plumspirit_engine::midi::export_to_bytes(&doc).unwrap(), original);
    history.redo(Arc::make_mut(&mut doc)).unwrap().unwrap();
    assert_eq!(plumspirit_engine::midi::export_to_bytes(&doc).unwrap(), generated);
    h.set_world(Some(World::new(Arc::clone(&doc), history.incarnations().snapshot())));
    h.run("stale.lua","local t=plum.transaction{} t:insert_notes(plum.project.current():track(1),{{start=960,gate=120,key=64,velocity=80}}) t:commit()").unwrap();
    let mut commits = h.take_commits().unwrap();
    let mut changed = Arc::new((*doc).clone());
    assert_eq!(commits.apply(&mut history, &mut changed).unwrap_err(), tx::CommitError::ProjectChanged);
}
#[test]
fn unlimited_runtime_worker_does_not_leak_unlimited_to_next_job() {
    use worker::{ScriptJob, ScriptWorker};
    let mut w = ScriptWorker::spawn(
        Limits { time: Duration::from_millis(5), ..Limits::default() },
        vec![],
        &Scripts::default(),
    )
    .unwrap();
    let make = || ScriptJob {
        file: "worker.lua".into(),
        source: "local t=os.clock() repeat plum.yield() until os.clock()-t>.03".into(),
        world: None,
        time_limit: None,
    };
    w.submit_with_stroke_runtime(make(), false, None, RunTime::Unlimited).unwrap();
    assert!(w.wait(Duration::from_secs(2)).unwrap().result.is_ok());
    w.submit(make()).unwrap();
    assert_eq!(w.wait(Duration::from_secs(2)).unwrap().result.unwrap_err().category, Category::TimeLimit);
}
#[test]
fn unlimited_runtime_panel_cancel_still_stops_job() {
    let h = host(Limits { time: Duration::from_millis(5), ..Limits::default() }, &[Capability::UiPanels]);
    let (client, receiver) = ui::channel(ID);
    h.lua.app_data_mut::<ui::Slot>().unwrap().client = Some(client);
    let (files, _receiver) = bridge::channel(ID);
    {
        let mut session = h.lua.app_data_mut::<bridge::Session>().unwrap();
        session.client = Some(files);
        session.interactive = true;
    }
    let driver = std::thread::spawn(move || {
        let panel = receiver.recv_timeout(Duration::from_secs(2)).unwrap();
        std::thread::sleep(Duration::from_millis(40));
        assert!(!panel.closed());
        panel.fail(ui::CANCELED);
    });
    let err = h
        .run(
            "panel-cancel.lua",
            r#"
        local p=plum.ui.open_panel{title='Unlimited cancellation',content={kind='label',id='wait',label='Waiting'}}
        while true do p:next_event() end
    "#,
        )
        .unwrap_err();
    driver.join().unwrap();
    assert_eq!(err.category, Category::Canceled);
    assert!(h.take_commits().is_none());
}
#[test]
fn clear_progress_resets_fraction_without_disabling_budget() {
    let h = Host::new(Limits::default(), []).unwrap();
    h.run("reset-progress.lua", "plum.progress(.02,'Reading notes'); plum.clear_progress('Waiting for input')")
        .unwrap();
    {
        let state = h.progress_handle();
        let state = state.lock().unwrap();
        assert_eq!(state.fraction, None);
        assert_eq!(state.message, "Waiting for input");
    }
    let cancel = h.cancel_handle();
    h.lua
        .globals()
        .set(
            "cancel_now",
            h.lua
                .create_function(move |_, ()| {
                    cancel.store(true, Ordering::SeqCst);
                    Ok(())
                })
                .unwrap(),
        )
        .unwrap();
    let error = h.run("reset-cancel.lua", "cancel_now();plum.clear_progress('Canceled')").unwrap_err();
    assert_eq!(error.category, Category::Canceled);
}
