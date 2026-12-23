//! External MIDI output routes (Windows MIDI output devices through winmm, and OmniMIDI through KDMAPI).
//!
//! ```text
//!  synth worker ──ExternalSink (stamps each message with its ring position)──► route queue
//!                                                                                  │
//!  dispatcher thread ── sends each message when the device clock reaches it ───────┘──► MIDI device
//! ```
//!
//! The worker renders audio ahead of the device (up to the ring's ~85 ms). A message for an external device is
//! therefore not sent when the scheduler emits it, but when the audio it belongs to is played, so external instruments
//! stay in time with the internal synthesizer (the device's own output latency is not compensated).
//!
//! v1.0-Launch (L-B02, "the spam tone is lost"): each message carries its own sample position — the block's ring
//! position plus the message's frame offset in the block ([`SynthSink::at_offset`]) — and the dispatcher sends it when
//! the **device clock** reaches that position: the audio callback publishes where the device is and when
//! ([`ClockAnchor`]), and the dispatcher interpolates between callbacks and waits for each message with a
//! high-resolution sleep plus a short spin. Before, every message of a device period was released at once when the
//! callback consumed it (WASAPI: every 10 ms), which turned rapid repeated notes into 100 Hz bursts.
//!
//! The dispatcher never holds the queue lock while it talks to the device, so a slow device (a busy KDMAPI synth) never
//! blocks the synth worker that queues messages (L-B05). Stuck-note safety: the route remembers which keys it has
//! turned on. Pause, seek, loop restarts that reset the device, route changes and closing all end them (note-offs,
//! sustain off, All Notes Off) and drop queued messages that were never heard — including a batch the dispatcher took
//! out of the queue just before (an epoch check under the send lock). A device that stops accepting messages
//! (unplugged) marks its route failed; the transport reports it and the project is unchanged.
//!
//! Only Windows has a backend; elsewhere no external outputs are listed.

use super::engine::Shared;
use plumspirit_engine::model::conductor::{SYSEX_ALL_DEVICES, master_volume_sysex};
use plumspirit_engine::playback::SynthSink;
use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Hard queue limit, including required releases and ordered controls.
const MAX_PENDING: usize = 262_144;

/// Messages the dispatcher takes from the queue at a time.
const DISPATCH_BATCH: usize = 4_096;
/// A channel packet occupies at most 768 bytes and one due timestamp.
const CHANNEL_BATCH_EVENTS: usize = 256;
const MIN_CHANNEL_BATCH: usize = 8;

/// L-B06: an output with this many messages waiting is shown as catching up.
pub const CATCHING_UP: usize = DISPATCH_BATCH;

/// Fidelity can wait here. Keep-time instead reserves the remaining
/// queue space for releases and ordered channel messages.
pub const KEEP_ALL_HIGH_WATER: usize = MAX_PENDING - 131_072;

/// Bounds producer work during one 64-frame refill for Keep song time.
/// Note Offs and ordered state do not use onset slots.
const REALTIME_ONSETS_PER_BLOCK: usize = 2_048;

/// L-B02: where the audio device is — the anchor its latest callback published: the ring position of the first sample
/// it took (`read`), how many samples (`took`, interleaved stereo) and when (`nanos`, since the engine's epoch).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClockAnchor {
    pub read: u64,
    pub took: u64,
    pub nanos: u64,
}

impl ClockAnchor {
    /// How far past `read` the clock may run before the next callback: the samples taken plus half again (a late
    /// callback never lets MIDI run more than half a period ahead of the audio; nothing runs ahead of audio the device
    /// did not take).
    fn reach(&self) -> u64 {
        self.took + self.took / 2
    }

    /// The ring position the device has reached at `now` (ns), `rate` ring samples per second (2 × the sample rate).
    pub fn position_at(&self, now: u64, rate: u64) -> u64 {
        let elapsed = now.saturating_sub(self.nanos);
        let adv = u128::from(elapsed) * u128::from(rate) / 1_000_000_000;
        self.read + u64::try_from(adv).unwrap_or(u64::MAX).min(self.reach())
    }

    /// When (ns) the clock reaches ring position `at`: now or before for a past position, `None` beyond what this
    /// anchor covers (wait for the next callback).
    pub fn due_at(&self, at: u64, rate: u64) -> Option<u64> {
        let Some(d) = at.checked_sub(self.read) else {
            return Some(self.nanos);
        };
        if d > self.reach() || rate == 0 {
            return None;
        }
        let ns = (u128::from(d) * 1_000_000_000).div_ceil(u128::from(rate));
        Some(self.nanos + u64::try_from(ns).unwrap_or(u64::MAX))
    }
}

/// A MIDI output the routes can write to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchDelivery {
    Sent,
    /// The packet never reached the driver's send entry point.
    Unsent,
    /// Some or all events may have been accepted. They must never be resent.
    Uncertain,
}

pub trait MidiPort: Send + Sync {
    /// A short message: `status | d0 << 8 | d1 << 16`. False when the device refused it.
    fn short(&self, msg: u32) -> bool;
    /// A complete System Exclusive message.
    fn sysex(&self, bytes: &[u8]) -> bool;
    fn supports_channel_batch(&self) -> bool {
        false
    }
    fn channel_batch(&self, _bytes: &[u8]) -> BatchDelivery {
        BatchDelivery::Unsent
    }
}

#[cfg(windows)]
impl MidiPort for crate::platform::MidiOut {
    fn short(&self, msg: u32) -> bool {
        crate::platform::MidiOut::short(self, msg)
    }
    fn sysex(&self, bytes: &[u8]) -> bool {
        crate::platform::MidiOut::sysex(self, bytes)
    }
}

/// Names of the MIDI output devices on this computer (Windows; none elsewhere).
pub fn available_outputs() -> Vec<String> {
    crate::platform::midi_output_names()
}

/// Whether this build can play to external MIDI devices.
pub const EXTERNAL_SUPPORTED: bool = cfg!(windows);

/// Label of OmniMIDI's direct interface in every chooser.
pub const KDMAPI_LABEL: &str = "OmniMIDI (KDMAPI)";

/// Where tracks set to "Internal" play (v1.0-beta1 B1-0135, Audio Settings → Default output; an application setting,
/// never in the project). A track routed to a named device in Track Properties keeps that device.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum OutputTarget {
    /// PlumSpirit's SoundFont synthesizer (always works).
    #[default]
    Internal,
    /// An installed Windows MIDI output device, by its system name.
    Device(String),
    /// OmniMIDI through its Keppy's Direct MIDI API (no WinMM layer).
    Kdmapi,
}

impl OutputTarget {
    pub fn label(&self) -> String {
        match self {
            OutputTarget::Internal => "Internal SoundFont Synthesizer".to_owned(),
            OutputTarget::Device(n) => n.clone(),
            OutputTarget::Kdmapi => KDMAPI_LABEL.to_owned(),
        }
    }

    pub fn kind(&self) -> ProviderKind {
        match self {
            OutputTarget::Internal => ProviderKind::Internal,
            OutputTarget::Device(_) => ProviderKind::Device,
            OutputTarget::Kdmapi => ProviderKind::Kdmapi,
        }
    }

    /// Settings text: `internal`, `kdmapi` or `device:<name>`.
    pub fn to_setting(&self) -> String {
        match self {
            OutputTarget::Internal => "internal".to_owned(),
            OutputTarget::Device(n) => format!("device:{n}"),
            OutputTarget::Kdmapi => "kdmapi".to_owned(),
        }
    }

    pub fn from_setting(s: &str) -> Option<OutputTarget> {
        match s {
            "internal" => Some(OutputTarget::Internal),
            "kdmapi" => Some(OutputTarget::Kdmapi),
            _ => s.strip_prefix("device:").filter(|n| !n.trim().is_empty()).map(|n| OutputTarget::Device(n.to_owned())),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProviderKind {
    Internal,
    Device,
    Kdmapi,
}

impl ProviderKind {
    pub fn name(self) -> &'static str {
        match self {
            ProviderKind::Internal => "Internal SoundFont",
            ProviderKind::Device => "Windows MIDI device",
            ProviderKind::Kdmapi => "OmniMIDI KDMAPI",
        }
    }
}

/// One choice of the output chooser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputInfo {
    pub target: OutputTarget,
    pub available: bool,
    /// Why it cannot be used now (a sentence), or a detail (KDMAPI version).
    pub reason: Option<String>,
}

impl OutputInfo {
    pub fn label(&self) -> String {
        self.target.label()
    }

    pub fn kind(&self) -> ProviderKind {
        self.target.kind()
    }
}

/// What the system offers now: `devices` (WinMM names in device order) and the KDMAPI probe (`Ok(version)` /
/// `Err(reason)`). Internal comes first and is always available; the KDMAPI entry is always listed (with its reason
/// when it cannot be used) so the choice is never hidden.
pub fn outputs_from(devices: &[String], kdmapi: Result<String, String>, external: bool) -> Vec<OutputInfo> {
    let mut list = vec![OutputInfo { target: OutputTarget::Internal, available: true, reason: None }];
    let mut seen: Vec<&str> = Vec::new();
    for n in devices {
        if seen.contains(&n.as_str()) {
            continue; // two devices with one name: the first is the one opened
        }
        seen.push(n);
        list.push(OutputInfo { target: OutputTarget::Device(n.clone()), available: true, reason: None });
    }
    let (available, reason) = if !external {
        (false, "OmniMIDI KDMAPI is available in the Windows version.".to_owned())
    } else {
        match kdmapi {
            Ok(v) => (true, v),
            Err(e) => (false, e),
        }
    };
    list.push(OutputInfo { target: OutputTarget::Kdmapi, available, reason: Some(reason) });
    list
}

/// The list with `selected` kept as an unavailable entry when the system no longer offers it (a stale device name stays
/// visible, never silently replaced).
pub fn with_selected(mut list: Vec<OutputInfo>, selected: &OutputTarget) -> Vec<OutputInfo> {
    if !list.iter().any(|o| &o.target == selected) {
        list.push(OutputInfo {
            target: selected.clone(),
            available: false,
            reason: Some(format!("“{}” is not connected.", selected.label())),
        });
    }
    list
}

/// Every output PlumSpirit can play to now (device enumeration and the
/// KDMAPI probe; call off the UI thread, it can take a moment).
pub fn list_outputs() -> Vec<OutputInfo> {
    outputs_from(&available_outputs(), crate::platform::kdmapi_probe(), EXTERNAL_SUPPORTED)
}

/// Opens an output synchronously (tests of the routing rules).
#[cfg(test)]
pub type OpenFn<'a> = dyn Fn(&OutputTarget) -> Result<Arc<dyn MidiPort>, String> + 'a;

/// L-B06: an opener a background thread can own ([`connect`]).
pub type SharedOpener = dyn Fn(&OutputTarget) -> Result<Arc<dyn MidiPort>, String> + Send + Sync;

/// Opens `target` for playback (`Internal` has no port).
pub fn open_target(target: &OutputTarget) -> Result<Arc<dyn MidiPort>, String> {
    match target {
        OutputTarget::Internal => Err("The internal synthesizer has no MIDI port.".to_owned()),
        OutputTarget::Device(n) => open_output(n),
        OutputTarget::Kdmapi => open_kdmapi(),
    }
}

/// OmniMIDI's KDMAPI entry points as plain closures (B1-0136): the platform layer builds them from `OmniMIDI.dll`
/// (`platform::kdmapi_fns`), tests use fakes. None of them may panic (they wrap FFI calls).
pub struct KdmapiFns {
    /// `InitializeKDMAPIStream`: starts OmniMIDI's threads; false = failed.
    pub init: Box<dyn Fn() -> bool + Send + Sync>,
    /// `TerminateKDMAPIStream`.
    pub terminate: Box<dyn Fn() -> bool + Send + Sync>,
    /// `ResetKDMAPIStream` (resets every channel), when exported.
    pub reset: Option<Box<dyn Fn() + Send + Sync>>,
    /// `SendDirectData` (buffered; "fails quietly", so it reports nothing).
    pub send: Box<dyn Fn(u32) + Send + Sync>,
    /// `PrepareLongData` / `SendDirectLongData` / `UnprepareLongData` for a complete F0 … F7 message, when exported.
    pub sysex: Option<Box<SysexFn>>,
    pub channel_batch: Option<Box<ChannelBatchFn>>,
}

/// Sends one complete SysEx message; false when it was not taken.
pub type SysexFn = dyn Fn(&[u8]) -> bool + Send + Sync;
pub type ChannelBatchFn = dyn Fn(&[u8]) -> BatchDelivery + Send + Sync;

/// The one KDMAPI stream of the process: started by the first route that opens it, shared by later ones, reset and
/// terminated when the last one closes. Start and stop are serialized, so a new stream never starts while the old one
/// is still terminating.
pub struct KdmapiStream {
    fns: KdmapiFns,
    lifecycle: Arc<Mutex<()>>,
    /// SysEx messages OmniMIDI refused or could not take (KDMAPI has no
    /// failure for short messages, so the route never fails on SysEx alone).
    pub sysex_refused: AtomicU64,
}

impl MidiPort for KdmapiStream {
    fn short(&self, msg: u32) -> bool {
        (self.fns.send)(msg);
        true
    }
    fn sysex(&self, bytes: &[u8]) -> bool {
        let ok = self.fns.sysex.as_ref().is_some_and(|f| f(bytes));
        if !ok && self.sysex_refused.fetch_add(1, Ordering::Relaxed) == 0 {
            log::warn!("OmniMIDI KDMAPI did not take a SysEx message (Master Volume)");
        }
        true
    }
    fn supports_channel_batch(&self) -> bool {
        self.fns.channel_batch.is_some()
    }
    fn channel_batch(&self, bytes: &[u8]) -> BatchDelivery {
        self.fns.channel_batch.as_ref().map_or(BatchDelivery::Unsent, |send| send(bytes))
    }
}

impl Drop for KdmapiStream {
    fn drop(&mut self) {
        let _serial = self.lifecycle.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(reset) = &self.fns.reset {
            reset();
        }
        if !(self.fns.terminate)() {
            log::warn!("OmniMIDI could not stop its KDMAPI stream cleanly");
        }
        log::info!("OmniMIDI KDMAPI stream closed");
    }
}

/// Where the shared stream lives (one per process; tests make their own).
#[derive(Default)]
pub struct KdmapiSlot {
    stream: Mutex<std::sync::Weak<KdmapiStream>>,
    lifecycle: Arc<Mutex<()>>,
}

impl KdmapiSlot {
    /// The running stream, or a new one from `load` (loaded and started only when none is running).
    pub fn open(&self, load: impl FnOnce() -> Result<KdmapiFns, String>) -> Result<Arc<KdmapiStream>, String> {
        let mut slot = self.stream.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(s) = slot.upgrade() {
            return Ok(s);
        }
        let fns = load()?;
        let _serial = self.lifecycle.lock().unwrap_or_else(|p| p.into_inner());
        if !(fns.init)() {
            return Err(format!(
                "{KDMAPI_LABEL} could not start (InitializeKDMAPIStream failed; OmniMIDI may be busy or misconfigured)."
            ));
        }
        log::info!("OmniMIDI KDMAPI stream started");
        let s =
            Arc::new(KdmapiStream { fns, lifecycle: Arc::clone(&self.lifecycle), sysex_refused: AtomicU64::new(0) });
        *slot = Arc::downgrade(&s);
        Ok(s)
    }

    /// Whether a stream is running now.
    #[cfg(test)]
    pub fn is_running(&self) -> bool {
        self.stream.lock().map(|w| w.strong_count() > 0).unwrap_or(false)
    }
}

static KDMAPI: std::sync::LazyLock<KdmapiSlot> = std::sync::LazyLock::new(KdmapiSlot::default);

/// OmniMIDI through KDMAPI (B1-0136): the process-wide stream, started on
/// first use. Fails with the probe's reason when OmniMIDI cannot be used.
fn open_kdmapi() -> Result<Arc<dyn MidiPort>, String> {
    KDMAPI.open(crate::platform::kdmapi_fns).map(|s| s as Arc<dyn MidiPort>)
}

/// The default output's state, for the transport and diagnostics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutputHealth {
    /// The internal synthesizer (nothing to open).
    Internal,
    /// Opens at the next Play.
    Idle,
    /// L-B06: still opening (a slow KDMAPI start) — playback runs, its tracks join at the playhead when it is ready.
    Connecting,
    /// Open and accepting messages.
    Open,
    /// Could not be opened; tracks play on the internal synthesizer.
    Unavailable(String),
    /// Stopped accepting messages during playback (unplugged).
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputStatus {
    pub target: OutputTarget,
    pub health: OutputHealth,
    /// Messages dropped because the device fell behind (queue full).
    pub dropped: u64,
    /// Messages sent, and the largest send delay after a message was due
    /// (ring samples; the ring is interleaved stereo).
    pub sent: u64,
    pub max_lag_samples: u64,
    /// L-B06: messages due or queued and not yet sent (a slow output catching up).
    pub waiting: usize,
    pub delivery: DeliveryStats,
}

impl OutputStatus {
    /// Something the user should look at.
    pub fn is_warning(&self) -> bool {
        matches!(self.health, OutputHealth::Unavailable(_) | OutputHealth::Failed(_)) || self.dropped > 0
    }

    pub fn health_text(&self) -> String {
        let mut s = match &self.health {
            OutputHealth::Internal => "ready".to_owned(),
            OutputHealth::Idle => "opens at the next Play".to_owned(),
            OutputHealth::Connecting => {
                "connecting — playback runs; its tracks join at the playhead when it is ready".to_owned()
            }
            OutputHealth::Open => "open".to_owned(),
            OutputHealth::Unavailable(r) => {
                format!("unavailable — {r} The internal synthesizer plays instead.")
            }
            OutputHealth::Failed(r) => {
                format!("stopped — {r} The internal synthesizer plays instead.")
            }
        };
        if self.waiting >= CATCHING_UP {
            s.push_str(&format!(" · catching up ({} messages waiting)", self.waiting));
        }
        if self.dropped > 0 {
            s.push_str(&format!(" · {} messages dropped", self.dropped));
        }
        s
    }
}

/// Opens the output named `name`.
pub fn open_output(name: &str) -> Result<Arc<dyn MidiPort>, String> {
    let names = available_outputs();
    let Some(id) = names.iter().position(|n| n == name) else {
        return Err(format!("The MIDI output “{name}” is not connected."));
    };
    open_id(id as u32, name)
}

#[cfg(windows)]
fn open_id(id: u32, name: &str) -> Result<Arc<dyn MidiPort>, String> {
    crate::platform::MidiOut::open(id).map(|p| Arc::new(p) as Arc<dyn MidiPort>).map_err(|code| {
        format!("The MIDI output “{name}” could not be opened (it may be in use by another program; error {code}).")
    })
}

#[cfg(not(windows))]
fn open_id(_id: u32, name: &str) -> Result<Arc<dyn MidiPort>, String> {
    Err(format!("The MIDI output “{name}” cannot be used: external MIDI output is available on Windows only."))
}

fn pack(status: u8, d0: u8, d1: u8) -> u32 {
    u32::from(status) | (u32::from(d0 & 0x7F) << 8) | (u32::from(d1 & 0x7F) << 16)
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Msg {
    Short(u32),
    /// The score's exact strike/release ID, including overlapping same-key notes.
    Note(u32, u64),
    NoteEpoch,
    Master(u16),
    /// v1.0-beta2 (B2-F12B): a system reset of the song, sent as it is.
    Sysex(Arc<[u8]>),
}

impl Msg {
    fn channel_word(&self) -> Option<u32> {
        match *self {
            Msg::Short(m) | Msg::Note(m, _) if (0x80..0xF0).contains(&(m & 0xFF)) => Some(m),
            _ => None,
        }
    }
}

fn encode_channel_packet(words: &[u32], bytes: &mut [u8; CHANNEL_BATCH_EVENTS * 3]) -> usize {
    let (mut n, mut running) = (0, 0);
    for &word in words {
        let status = word as u8;
        if status != running {
            bytes[n] = status;
            running = status;
            n += 1;
        }
        bytes[n] = ((word >> 8) & 0x7F) as u8;
        n += 1;
        if status & 0xE0 != 0xC0 {
            bytes[n] = ((word >> 16) & 0x7F) as u8;
            n += 1;
        }
    }
    n
}

/// Bounded logarithmic histogram of wall time spent inside platform calls.
#[derive(Default)]
struct CallLatency {
    buckets: [AtomicU64; 24],
    max_ns: AtomicU64,
}

impl CallLatency {
    fn record(&self, elapsed: Duration) {
        let ns = elapsed.as_nanos().min(u128::from(u64::MAX)) as u64;
        let micros = ns.div_ceil(1_000).max(1);
        let bucket = (micros.ilog2() as usize).min(self.buckets.len() - 1);
        self.buckets[bucket].fetch_add(1, Ordering::Relaxed);
        self.max_ns.fetch_max(ns, Ordering::Relaxed);
    }

    fn snapshot(&self) -> CallLatencyReport {
        let buckets = self.buckets.each_ref().map(|b| b.load(Ordering::Relaxed));
        let count = buckets.iter().sum::<u64>();
        let percentile = |percent: u64| {
            let goal = count.saturating_mul(percent).div_ceil(100);
            let mut seen = 0;
            buckets
                .iter()
                .enumerate()
                .find_map(|(i, n)| {
                    seen += n;
                    (goal != 0 && seen >= goal).then_some((1u64 << (i + 1)) - 1)
                })
                .unwrap_or(0)
        };
        CallLatencyReport {
            count,
            p50_us: percentile(50),
            p95_us: percentile(95),
            p99_us: percentile(99),
            max_ns: self.max_ns.load(Ordering::Relaxed),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CallLatencyReport {
    pub count: u64,
    pub p50_us: u64,
    pub p95_us: u64,
    pub p99_us: u64,
    pub max_ns: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeliveryStats {
    pub peak_pending: usize,
    /// Time past the front message's deadline, in interleaved ring samples.
    pub oldest_due_samples: u64,
    pub short: CallLatencyReport,
    pub sysex: CallLatencyReport,
    pub refused: u64,
    pub paired_offs: u64,
    pub expired_ons: u64,
    pub admission_skipped: u64,
    pub unavailable: u64,
    pub channel_batches: u64,
    pub batched_messages: u64,
    pub batch_bytes: u64,
    pub uncertain_messages: u64,
    pub channel_batch_supported: bool,
    pub sender_ns: u64,
    pub batch: CallLatencyReport,
    pub aborted: u64,
}

fn note_on(m: u32) -> bool {
    m & 0xF0 == 0x90 && (m >> 16) & 0x7F != 0
}

struct RouteState {
    /// (ring sample position at which the message is due, message).
    pending: VecDeque<(u64, Msg)>,
    peak_pending: usize,
    release: bool,
}

/// What the device was sent (under the send lock).
struct OutState {
    /// Keys turned on and not yet off, per channel (bit = key).
    sounding: [u128; 16],
    short_calls: u64,
    expired: HashSet<u64>,
}

impl OutState {
    fn track_short(&mut self, word: u32) {
        let ch = (word & 15) as usize;
        let key = (word >> 8) & 127;
        match word & 0xF0 {
            0x90 if note_on(word) => self.sounding[ch] |= 1u128 << key,
            0x80 | 0x90 => self.sounding[ch] &= !(1u128 << key),
            _ => {}
        }
    }
}

/// L-B06: where a route is on its way to playing (`ExternalRoute::link`). `Connecting` → (port opened on its thread)
/// `Opened` → (the transport asked the worker to re-position) `Joining` → (the worker's next seek reset it) `Live`.
/// Only a live route queues messages: before, the song's messages for it are counted in `not_ready` and never sent
/// later (no backlog dump); the seek that makes it live restores every channel at the playhead and strikes the notes
/// held there again.
const LINK_CONNECTING: u8 = 0;
const LINK_OPENED: u8 = 1;
const LINK_JOINING: u8 = 2;
const LINK_LIVE: u8 = 3;

/// One external output in use by the playing project.
pub struct ExternalRoute {
    pub name: String,
    /// What it plays to (never `Internal`): tracks routed to a device match
    /// `Device(name)`; the default output matches its own target.
    pub target: OutputTarget,
    /// Set once: at creation, or by the thread that opens it ([`connect`]).
    port: OnceLock<Arc<dyn MidiPort>>,
    link: AtomicU8,
    /// Why opening it failed (it is then failed too).
    open_error: Mutex<Option<String>>,
    /// Messages of the song not sent because the output was not live yet.
    pub not_ready: AtomicU64,
    /// The queue (the worker pushes, the dispatcher takes; never held while the device is called).
    state: Mutex<RouteState>,
    /// Serializes everything sent to the device.
    out: Mutex<OutState>,
    /// Incremented by every flush: a batch taken from the queue before a flush is never sent after it.
    flushes: AtomicU64,
    failed: AtomicBool,
    overload: AtomicBool,
    /// Messages dropped because the queue was full.
    pub dropped: AtomicU64,
    /// B1-0137: messages handed to the port, and the largest delay between a
    /// message becoming due and its send (ring samples).
    pub sent: AtomicU64,
    pub max_lag: AtomicU64,
    refused: AtomicU64,
    paired_offs: AtomicU64,
    expired_ons: AtomicU64,
    admission_skipped: AtomicU64,
    aborted: AtomicU64,
    keep_all: AtomicBool,
    managed: AtomicBool,
    short_latency: CallLatency,
    sysex_latency: CallLatency,
    batch_latency: CallLatency,
    channel_batches: AtomicU64,
    batched_messages: AtomicU64,
    batch_bytes: AtomicU64,
    uncertain_messages: AtomicU64,
    sender_ns: AtomicU64,
    batch_disabled: AtomicBool,
}

impl ExternalRoute {
    #[cfg(test)]
    pub fn new(name: String, port: Arc<dyn MidiPort>) -> Arc<ExternalRoute> {
        Self::for_target(OutputTarget::Device(name), port)
    }

    /// A route to an output that is already open: live at once.
    #[cfg(test)]
    pub fn for_target(target: OutputTarget, port: Arc<dyn MidiPort>) -> Arc<ExternalRoute> {
        let r = Self::unopened(target);
        let _ = r.port.set(port);
        r.link.store(LINK_LIVE, Ordering::Release);
        Arc::new(r)
    }

    fn unopened(target: OutputTarget) -> ExternalRoute {
        ExternalRoute {
            name: target.label(),
            target,
            port: OnceLock::new(),
            link: AtomicU8::new(LINK_CONNECTING),
            open_error: Mutex::new(None),
            not_ready: AtomicU64::new(0),
            state: Mutex::new(RouteState { pending: VecDeque::new(), peak_pending: 0, release: false }),
            out: Mutex::new(OutState { sounding: [0; 16], short_calls: 0, expired: HashSet::new() }),
            flushes: AtomicU64::new(0),
            failed: AtomicBool::new(false),
            overload: AtomicBool::new(false),
            dropped: AtomicU64::new(0),
            sent: AtomicU64::new(0),
            max_lag: AtomicU64::new(0),
            refused: AtomicU64::new(0),
            paired_offs: AtomicU64::new(0),
            expired_ons: AtomicU64::new(0),
            admission_skipped: AtomicU64::new(0),
            aborted: AtomicU64::new(0),
            keep_all: AtomicBool::new(false),
            managed: AtomicBool::new(false),
            short_latency: CallLatency::default(),
            sysex_latency: CallLatency::default(),
            batch_latency: CallLatency::default(),
            channel_batches: AtomicU64::new(0),
            batched_messages: AtomicU64::new(0),
            batch_bytes: AtomicU64::new(0),
            uncertain_messages: AtomicU64::new(0),
            sender_ns: AtomicU64::new(0),
            batch_disabled: AtomicBool::new(false),
        }
    }

    pub fn has_failed(&self) -> bool {
        self.failed.load(Ordering::Acquire)
    }

    pub fn stopped_by_delivery_limit(&self) -> bool {
        self.has_failed() && self.overload.load(Ordering::Acquire)
    }

    pub fn failure_detail(&self) -> &'static str {
        if self.overload.load(Ordering::Acquire) {
            "exceeded its delivery safety limit."
        } else {
            "stopped accepting messages."
        }
    }

    /// L-B06: the result of opening its port (on the opening thread).
    fn attach(&self, opened: Result<Arc<dyn MidiPort>, String>) {
        match opened {
            Ok(port) => {
                let _ = self.port.set(port);
                let _ = self.link.compare_exchange(LINK_CONNECTING, LINK_OPENED, Ordering::AcqRel, Ordering::Acquire);
            }
            Err(e) => {
                if let Ok(mut slot) = self.open_error.lock() {
                    *slot = Some(e);
                }
                self.failed.store(true, Ordering::Release);
            }
        }
    }

    /// Still opening (neither open nor failed).
    pub fn is_connecting(&self) -> bool {
        self.link.load(Ordering::Acquire) == LINK_CONNECTING && !self.has_failed()
    }

    /// Why it could not be opened.
    pub fn open_error(&self) -> Option<String> {
        self.open_error.lock().ok().and_then(|e| e.clone())
    }

    /// Takes an output that finished opening into the join (`Opened` → `Joining`): true once per route — the caller
    /// then re-positions the worker, whose seek makes it live.
    pub fn begin_join(&self) -> bool {
        !self.has_failed()
            && self.link.compare_exchange(LINK_OPENED, LINK_JOINING, Ordering::AcqRel, Ordering::Acquire).is_ok()
    }

    /// The worker's seek reset it: an opened output goes live from here.
    fn join(&self) {
        if matches!(self.link.load(Ordering::Acquire), LINK_OPENED | LINK_JOINING) {
            self.link.store(LINK_LIVE, Ordering::Release);
        }
    }

    /// Queues and sends the song's messages.
    pub fn is_live(&self) -> bool {
        self.link.load(Ordering::Acquire) == LINK_LIVE
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, RouteState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn lock_out(&self) -> std::sync::MutexGuard<'_, OutState> {
        self.out.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Sends one message now and tracks sounding keys. Stops at the first failure.
    fn send(&self, st: &mut OutState, msg: Msg) {
        // Cleanup may still succeed after a refused call. Dispatch itself stops at the first failure and only cleanup
        // bypasses that gate. Not open yet: nothing was ever sent to it.
        let Some(port) = self.port.get() else {
            return;
        };
        let ok = match msg {
            Msg::Short(m) | Msg::Note(m, _) => {
                st.short_calls = st.short_calls.wrapping_add(1);
                let start = (st.short_calls % 64 == 1).then(Instant::now);
                let ok = port.short(m);
                if let Some(start) = start {
                    self.short_latency.record(start.elapsed());
                }
                if ok {
                    st.track_short(m);
                }
                ok
            }
            Msg::Master(v) => {
                let mut bytes = vec![0xF0];
                bytes.extend_from_slice(&master_volume_sysex(SYSEX_ALL_DEVICES, v));
                self.timed_sysex(port.as_ref(), &bytes)
            }
            // Sounding keys stay tracked: if the device keeps notes through a reset, Stop still ends them.
            Msg::Sysex(bytes) => self.timed_sysex(port.as_ref(), &bytes),
            Msg::NoteEpoch => return,
        };
        if ok {
            self.sent.fetch_add(1, Ordering::Relaxed);
        } else {
            self.refused.fetch_add(1, Ordering::Relaxed);
            if !self.failed.swap(true, Ordering::AcqRel) {
                log::warn!("MIDI output “{}” stopped accepting messages", self.name);
            }
        }
    }

    fn timed_sysex(&self, port: &dyn MidiPort, bytes: &[u8]) -> bool {
        let start = Instant::now();
        let ok = port.sysex(bytes);
        self.sysex_latency.record(start.elapsed());
        ok
    }

    pub fn delivery_stats(&self, released: u64) -> DeliveryStats {
        let st = self.lock();
        DeliveryStats {
            peak_pending: st.peak_pending,
            oldest_due_samples: st.pending.front().map_or(0, |p| released.saturating_sub(p.0)),
            short: self.short_latency.snapshot(),
            sysex: self.sysex_latency.snapshot(),
            refused: self.refused.load(Ordering::Relaxed),
            paired_offs: self.paired_offs.load(Ordering::Relaxed),
            expired_ons: self.expired_ons.load(Ordering::Relaxed),
            admission_skipped: self.admission_skipped.load(Ordering::Relaxed),
            unavailable: self.not_ready.load(Ordering::Relaxed),
            channel_batches: self.channel_batches.load(Ordering::Relaxed),
            batched_messages: self.batched_messages.load(Ordering::Relaxed),
            batch_bytes: self.batch_bytes.load(Ordering::Relaxed),
            uncertain_messages: self.uncertain_messages.load(Ordering::Relaxed),
            channel_batch_supported: self.port.get().is_some_and(|p| p.supports_channel_batch())
                && !self.batch_disabled.load(Ordering::Relaxed),
            sender_ns: self.sender_ns.load(Ordering::Relaxed),
            batch: self.batch_latency.snapshot(),
            aborted: self.aborted.load(Ordering::Relaxed),
        }
    }

    pub fn set_keep_all(&self, keep_all: bool) {
        self.keep_all.store(keep_all, Ordering::Release);
    }

    fn push(&self, at: u64, msg: Msg) -> bool {
        if !self.is_live() || self.has_failed() {
            self.not_ready.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        let mut st = self.lock();
        if self.has_failed() {
            self.not_ready.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        if st.pending.len() >= KEEP_ALL_HIGH_WATER
            && !self.keep_all.load(Ordering::Acquire)
            && matches!(msg, Msg::Note(m, _) if note_on(m))
        {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            self.admission_skipped.fetch_add(1, Ordering::Relaxed);
            self.paired_offs.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        if st.pending.len() == MAX_PENDING {
            self.abort(&mut st, 1, "hard queue limit reached");
            return false;
        }
        st.pending.push_back((at, msg));
        st.peak_pending = st.peak_pending.max(st.pending.len());
        true
    }

    fn clear(&self, st: &mut RouteState) {
        st.pending.clear();
        st.release = true;
        self.flushes.fetch_add(1, Ordering::AcqRel);
    }

    fn abort(&self, st: &mut RouteState, extra: usize, reason: &str) {
        self.aborted.fetch_add((st.pending.len() + extra) as u64, Ordering::Relaxed);
        self.overload.store(true, Ordering::Release);
        self.failed.store(true, Ordering::Release);
        self.clear(st);
        log::warn!("MIDI output “{}” stopped: {reason}", self.name);
    }

    #[cfg(test)]
    pub fn dispatch(&self, read: u64) -> Option<u64> {
        let mut batch = Vec::new();
        loop {
            let next = self.dispatch_batch(read, 0, &mut batch, || read);
            if !next.is_some_and(|at| at <= read) {
                return next;
            }
        }
    }

    /// Extract one bounded batch, release the queue lock, then issue calls
    /// in FIFO order. A canceled epoch is checked before each call.
    fn dispatch_batch(
        &self, read: u64, rate: u64, batch: &mut Vec<(u64, Msg)>, mut position: impl FnMut() -> u64,
    ) -> Option<u64> {
        let started = Instant::now();
        let (epoch, release, next) = {
            let mut st = self.lock();
            let release = std::mem::take(&mut st.release);
            while batch.len() < DISPATCH_BATCH && st.pending.front().is_some_and(|p| p.0 <= read) {
                batch.push(st.pending.pop_front().expect("due front"));
            }
            (self.flushes.load(Ordering::Acquire), release, st.pending.front().map(|p| p.0))
        };
        if !release && batch.is_empty() {
            return next;
        }

        let mut out = self.lock_out();
        if release {
            self.release_keys(&mut out);
        }
        let keep_all = self.keep_all.load(Ordering::Acquire);
        let mut now = read;
        let channel_port = self.port.get().filter(|p| p.supports_channel_batch());
        let mut i = 0;
        while i < batch.len() {
            if self.flushes.load(Ordering::Acquire) != epoch || self.has_failed() {
                break;
            }
            if i % 16 == 0 {
                now = now.max(position());
            }
            let (at, msg) = &batch[i];
            let lag = now.saturating_sub(*at);
            if let Some(port) = channel_port
                && (rate == 0 || keep_all || lag <= rate / 20)
                && out.expired.is_empty()
                && !self.batch_disabled.load(Ordering::Relaxed)
                && msg.channel_word().is_some()
            {
                let taken = self.send_due_channel_batch(port.as_ref(), &mut out, epoch, &batch[i..]);
                if taken != 0 {
                    i += taken;
                    self.max_lag.fetch_max(lag, Ordering::Relaxed);
                    if self.has_failed() {
                        let mut st = self.lock();
                        self.abort(&mut st, batch.len() - i, "channel batch delivery was uncertain");
                        break;
                    }
                    now = now.max(position());
                    continue;
                }
                if self.flushes.load(Ordering::Acquire) != epoch || self.has_failed() {
                    break;
                }
            }
            let msg = msg.clone();
            i += 1;
            match msg {
                Msg::NoteEpoch => {
                    out.expired.clear();
                    continue;
                }
                Msg::Note(m, id) if note_on(m) && rate != 0 && !keep_all && lag > rate / 20 => {
                    if out.expired.len() == MAX_PENDING {
                        let mut st = self.lock();
                        if self.flushes.load(Ordering::Acquire) == epoch {
                            self.abort(&mut st, 1 + batch.len() - i, "expired note tracking limit reached");
                        }
                        break;
                    }
                    out.expired.insert(id);
                    self.expired_ons.fetch_add(1, Ordering::Relaxed);
                    self.dropped.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                Msg::Note(m, id) if !note_on(m) && out.expired.remove(&id) => {
                    self.paired_offs.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                _ => {}
            }
            if rate != 0 && !keep_all && lag > rate / 4 {
                // An ordered control or a necessary release cannot be
                // skipped in isolation. Stop this route and release it.
                let mut st = self.lock();
                if self.flushes.load(Ordering::Acquire) == epoch {
                    self.abort(&mut st, 1 + batch.len() - i, "essential MIDI delivery exceeded 250 ms");
                }
                break;
            }
            self.max_lag.fetch_max(lag, Ordering::Relaxed);
            self.send(&mut out, msg);
            if self.has_failed() {
                let mut st = self.lock();
                self.aborted.fetch_add((st.pending.len() + batch.len() - i) as u64, Ordering::Relaxed);
                self.clear(&mut st);
                break;
            }
        }
        batch.clear();
        self.sender_ns.fetch_add(started.elapsed().as_nanos() as u64, Ordering::Relaxed);
        next
    }

    /// A packet uses exactly one due timestamp. SysEx, epochs, master volume and non-channel messages end the run. An
    /// uncertain send stops the route, because retrying individual events could duplicate notes.
    fn send_due_channel_batch(
        &self, port: &dyn MidiPort, out: &mut OutState, epoch: u64, events: &[(u64, Msg)],
    ) -> usize {
        let at = events[0].0;
        let mut words = [0; CHANNEL_BATCH_EVENTS];
        let mut n = 0;
        for ((stamp, msg), slot) in events.iter().zip(&mut words) {
            if *stamp != at {
                break;
            }
            let Some(word) = msg.channel_word() else {
                break;
            };
            *slot = word;
            n += 1;
        }
        if n < MIN_CHANNEL_BATCH || self.flushes.load(Ordering::Acquire) != epoch || self.has_failed() {
            return 0;
        }
        let words = &words[..n];
        let mut bytes = [0; CHANNEL_BATCH_EVENTS * 3];
        let len = encode_channel_packet(words, &mut bytes);
        let bytes = &bytes[..len];
        let start = Instant::now();
        let result = port.channel_batch(bytes);
        self.batch_latency.record(start.elapsed());
        match result {
            BatchDelivery::Sent => {
                for &word in words {
                    out.track_short(word);
                }
                self.sent.fetch_add(n as u64, Ordering::Relaxed);
                self.channel_batches.fetch_add(1, Ordering::Relaxed);
                self.batched_messages.fetch_add(n as u64, Ordering::Relaxed);
                self.batch_bytes.fetch_add(bytes.len() as u64, Ordering::Relaxed);
                n
            }
            BatchDelivery::Unsent => {
                self.batch_disabled.store(true, Ordering::Relaxed);
                0
            }
            BatchDelivery::Uncertain => {
                // Releases in a partial packet may have been lost. Keep
                // previous keys and every possibly started key for cleanup.
                for &word in words.iter().filter(|&&word| note_on(word)) {
                    out.track_short(word);
                }
                self.uncertain_messages.fetch_add(n as u64, Ordering::Relaxed);
                self.failed.store(true, Ordering::Release);
                n
            }
        }
    }

    /// Messages waiting to be sent.
    pub fn pending_len(&self) -> usize {
        self.lock().pending.len()
    }

    #[cfg(test)]
    pub fn has_pending(&self) -> bool {
        !self.lock().pending.is_empty()
    }

    /// Cancel the queued epoch immediately. The sender, never the audio
    /// worker, releases the device after any in-flight API call returns.
    pub fn flush_now(&self) {
        self.clear(&mut self.lock());
        #[cfg(test)]
        if !self.managed.load(Ordering::Acquire) {
            let mut out = self.lock_out();
            self.lock().release = false;
            self.release_keys(&mut out);
        }
    }

    fn release_keys(&self, out: &mut OutState) {
        if self.port.get().is_none() {
            return;
        }
        out.expired.clear();
        for ch in 0..16u8 {
            let mut keys = out.sounding[usize::from(ch)];
            while keys != 0 {
                let k = keys.trailing_zeros() as u8;
                keys &= keys - 1;
                self.send(out, Msg::Short(pack(0x80 | ch, k, 64)));
            }
            out.sounding[usize::from(ch)] = 0;
            // Sustain off, then All Notes Off (voices held by the pedal).
            self.send(out, Msg::Short(pack(0xB0 | ch, 64, 0)));
            self.send(out, Msg::Short(pack(0xB0 | ch, 123, 0)));
        }
    }
}

#[cfg(test)]
impl Drop for ExternalRoute {
    fn drop(&mut self) {
        if !self.managed.load(Ordering::Acquire) {
            self.flush_now();
        }
    }
}

/// L-B06: a route to `target` that opens on its own thread, so a slow start (OmniMIDI loading a large SoundFont before
/// `InitializeKDMAPIStream` returns, `plumspirit-flopp.log`: 9.4 s) never holds the UI thread, the playhead or the
/// other outputs. The route is `Connecting` until the open returns; dropped before that, the port opened late is closed
/// at once.
pub fn connect(target: OutputTarget, opener: Arc<SharedOpener>) -> Arc<ExternalRoute> {
    let route = Arc::new(ExternalRoute::unopened(target.clone()));
    let weak = Arc::downgrade(&route);
    let spawned = std::thread::Builder::new().name("plumspirit-midi-open".into()).spawn(move || {
        let opened = opener(&target);
        // Nobody waits for it any more: what was opened closes here.
        if let Some(r) = weak.upgrade() {
            r.attach(opened);
        }
    });
    if let Err(e) = spawned {
        route.attach(Err(format!("The MIDI output “{}” could not be opened (no thread: {e}).", route.name)));
    }
    route
}

/// The worker's view of a route: queues messages at their ring position — the block's (`stamp`, set by the worker
/// before every scheduler call) plus the message's frame offset in the block (L-B02).
pub struct ExternalSink {
    pub route: Arc<ExternalRoute>,
    pub stamp: u64,
    /// Frames into the block (stereo ring: 2 samples per frame).
    pub offset: u32,
    onset_slots: Option<usize>,
}

impl ExternalSink {
    pub fn new(route: Arc<ExternalRoute>) -> ExternalSink {
        ExternalSink { route, stamp: 0, offset: 0, onset_slots: None }
    }

    /// The block now scheduled starts at ring position `stamp`.
    pub fn set_block(&mut self, stamp: u64) {
        self.stamp = stamp;
        self.offset = 0;
        self.onset_slots = None;
    }

    /// Fixes the onset allowance at the start of this work slice. A sender
    /// draining the queue can make room for the next slice.
    pub fn begin_playback_block(&mut self, stamp: u64) {
        self.set_block(stamp);
        if !self.route.keep_all.load(Ordering::Acquire) {
            self.onset_slots =
                Some(KEEP_ALL_HIGH_WATER.saturating_sub(self.route.pending_len()).min(REALTIME_ONSETS_PER_BLOCK));
        }
    }

    fn at(&self) -> u64 {
        self.stamp + 2 * u64::from(self.offset)
    }
}

impl SynthSink for ExternalSink {
    // v0.9: a key above 127 (256-Key Mode) is never sent to a MIDI output — `pack` would fold it onto another key.
    fn note_on(&mut self, channel: u8, key: u8, velocity: u8) {
        if key > super::synth::MIDI_TOP_KEY {
            return;
        }
        self.route.push(self.at(), Msg::Short(pack(0x90 | (channel & 15), key, velocity)));
    }
    fn note_off(&mut self, channel: u8, key: u8) {
        if key > super::synth::MIDI_TOP_KEY {
            return;
        }
        self.route.push(self.at(), Msg::Short(pack(0x80 | (channel & 15), key, 64)));
    }
    fn scheduled_note_on(&mut self, channel: u8, key: u8, velocity: u8, id: u64) -> bool {
        if self.onset_slots == Some(0) {
            self.decline_starts(1);
            return false;
        }
        let queued = key <= super::synth::MIDI_TOP_KEY
            && self.route.push(self.at(), Msg::Note(pack(0x90 | (channel & 15), key, velocity), id));
        if queued && let Some(left) = &mut self.onset_slots {
            *left -= 1;
        }
        queued
    }
    fn declining_starts(&self) -> bool {
        self.onset_slots == Some(0) || !self.route.is_live() || self.route.has_failed()
    }
    fn decline_starts(&mut self, count: u64) {
        if !self.route.is_live() || self.route.has_failed() {
            self.route.not_ready.fetch_add(count, Ordering::Relaxed);
        } else {
            self.route.dropped.fetch_add(count, Ordering::Relaxed);
            self.route.admission_skipped.fetch_add(count, Ordering::Relaxed);
            self.route.paired_offs.fetch_add(count, Ordering::Relaxed);
        }
    }
    fn release_capacity_exhausted(&mut self) {
        if self.route.keep_all.load(Ordering::Acquire) && self.route.is_live() && !self.route.has_failed() {
            let mut state = self.route.lock();
            self.route.abort(&mut state, 1, "the scheduler's release table reached its limit");
        } else {
            self.decline_starts(1);
        }
    }
    fn scheduled_note_off(&mut self, channel: u8, key: u8, id: u64) {
        if key <= super::synth::MIDI_TOP_KEY {
            self.route.push(self.at(), Msg::Note(pack(0x80 | (channel & 15), key, 64), id));
        }
    }
    fn finish_note_epoch(&mut self) {
        self.route.push(self.at(), Msg::NoteEpoch);
    }
    fn channel_message(&mut self, status: u8, d0: u8, d1: u8) {
        self.route.push(self.at(), Msg::Short(pack(status, d0, d1)));
    }
    fn silence(&mut self) {
        self.route.flush_now();
    }
    /// Stops everything and brings every channel to the General MIDI power-on state (the scheduler then restores the
    /// song's state from there). The seek this belongs to is where an output that finished opening joins (L-B06).
    fn reset(&mut self) {
        self.route.join();
        self.route.flush_now();
        for ch in 0..16u8 {
            for (st, d0, d1) in [
                (0xB0, 121, 0), // Reset All Controllers
                (0xB0, 0, 0),   // Bank Select MSB / LSB
                (0xB0, 32, 0),
                (0xC0, 0, 0),  // Program 1
                (0xE0, 0, 64), // Pitch Bend center
                (0xB0, 7, 100),
                (0xB0, 10, 64),
                (0xB0, 11, 127),
                (0xB0, 91, 40),
                (0xB0, 93, 0),
            ] {
                self.route.push(self.at(), Msg::Short(pack(st | ch, d0, d1)));
            }
        }
    }
    fn master_volume(&mut self, value: u16) {
        self.route.push(self.at(), Msg::Master(value));
    }
    /// B2-F12B: the song's reset itself (the device handles GM / GS / XG).
    fn system_reset(&mut self, message: &[u8]) {
        self.route.push(self.at(), Msg::Sysex(message.into()));
    }
    fn timed(&self) -> bool {
        true
    }
    fn at_offset(&mut self, frames: u32) {
        self.offset = frames;
    }
}

/// One sender per distinct active destination. A blocked driver call
/// cannot hold another destination or the audio worker.
pub struct Dispatcher {
    shared: Arc<Shared>,
    rate: u64,
    senders: Vec<Sender>,
}

struct Sender {
    route: Arc<ExternalRoute>,
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

impl Drop for Sender {
    fn drop(&mut self) {
        self.route.flush_now();
        self.stop.store(true, Ordering::Release);
        // Drivers may block indefinitely. The sender retains its port and
        // cleans it up if the call returns, without delaying the UI.
    }
}

/// L-B02: waits until `due` (ns since `epoch`): a high-resolution sleep to shortly before, then a short spin (Windows
/// 10 1803+: `std::thread::sleep` uses a high-resolution waitable timer).
fn wait_until(shared: &Shared, due: u64) {
    loop {
        let now = shared.now_nanos();
        let Some(left) = due.checked_sub(now).filter(|&l| l > 0) else {
            return;
        };
        if left > 2_000_000 {
            std::thread::sleep(Duration::from_nanos(left - 1_000_000));
        } else if left > 400_000 {
            std::thread::sleep(Duration::from_nanos(left - 300_000));
        } else {
            std::hint::spin_loop();
            std::thread::yield_now();
        }
    }
}

impl Dispatcher {
    pub fn start(shared: &Arc<Shared>, sample_rate: u32) -> Result<Dispatcher, String> {
        Ok(Self { shared: Arc::clone(shared), rate: 2 * u64::from(sample_rate.max(1)), senders: Vec::new() })
    }

    pub fn set_routes(&mut self, routes: Vec<Arc<ExternalRoute>>) {
        self.senders.retain(|s| !s.thread.is_finished());
        for sender in &self.senders {
            if !routes.iter().any(|r| Arc::ptr_eq(r, &sender.route)) {
                sender.stop.store(true, Ordering::Release);
            }
        }
        for route in routes {
            if self.senders.iter().any(|s| Arc::ptr_eq(&s.route, &route)) {
                continue;
            }
            if self.senders.iter().any(|s| s.route.target == route.target) {
                // Do not start a second sender while the old handle may
                // still issue cleanup to the same destination.
                route.attach(Err("The previous MIDI sender is still closing.".to_owned()));
                continue;
            }
            if let Err(e) = self.start_route(Arc::clone(&route)) {
                route.attach(Err(format!("The MIDI output thread could not start: {e}.")));
            }
        }
    }

    fn start_route(&mut self, route: Arc<ExternalRoute>) -> std::io::Result<()> {
        let shared = Arc::clone(&self.shared);
        let rate = self.rate;
        let r = Arc::clone(&route);
        let stop = Arc::new(AtomicBool::new(false));
        let done = Arc::clone(&stop);
        route.managed.store(true, Ordering::Release);
        let thread = std::thread::Builder::new().name("plumspirit-midi-out".into()).spawn(move || {
            let position = || {
                shared
                    .clock()
                    .map_or_else(|| shared.ring.read_pos(), |clock| clock.position_at(shared.now_nanos(), rate))
            };
            let mut batch = Vec::new();
            let mut released = 0;
            while !done.load(Ordering::Acquire) {
                released = released.max(position());
                let next = r.dispatch_batch(released, rate, &mut batch, position);
                match (next, shared.clock()) {
                    (Some(at), Some(c)) => match c.due_at(at, rate) {
                        Some(due) => wait_until(&shared, due),
                        None => std::thread::sleep(Duration::from_micros(500)),
                    },
                    (Some(_), None) => std::thread::sleep(Duration::from_micros(500)),
                    (None, _) => std::thread::sleep(Duration::from_millis(1)),
                }
            }
            r.release_keys(&mut r.lock_out());
        })?;
        self.senders.push(Sender { route, stop, thread });
        Ok(())
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    struct PacketPort {
        outcome: BatchDelivery,
        calls: Mutex<Vec<Vec<u8>>>,
    }

    impl MidiPort for PacketPort {
        fn short(&self, word: u32) -> bool {
            self.calls.lock().unwrap().push(word.to_le_bytes()[..3].to_vec());
            true
        }
        fn sysex(&self, bytes: &[u8]) -> bool {
            self.calls.lock().unwrap().push(bytes.to_vec());
            true
        }
        fn supports_channel_batch(&self) -> bool {
            true
        }
        fn channel_batch(&self, bytes: &[u8]) -> BatchDelivery {
            self.calls.lock().unwrap().push(bytes.to_vec());
            self.outcome
        }
    }

    #[test]
    fn channel_packets_keep_running_status_order_and_due_time() {
        let port = Arc::new(PacketPort { outcome: BatchDelivery::Sent, calls: Mutex::new(Vec::new()) });
        let route = ExternalRoute::new("packet".to_owned(), Arc::clone(&port) as Arc<dyn MidiPort>);
        let mut sink = ExternalSink::new(Arc::clone(&route));
        for (status, a, b) in [
            (0xC0, 4, 0),
            (0xC0, 5, 0),
            (0xD0, 2, 0),
            (0x90, 60, 100),
            (0x90, 62, 96),
            (0x90, 64, 90),
            (0xE0, 0, 64),
            (0xB0, 64, 0),
        ] {
            sink.channel_message(status, a, b);
        }
        sink.system_reset(&[0xF0, 0x7E, 0x7F, 0x09, 0x01, 0xF7]);
        sink.at_offset(3);
        sink.note_off(0, 60);
        assert_eq!(route.dispatch(0), Some(6));
        assert_eq!(
            port.calls.lock().unwrap().as_slice(),
            &[
                vec![0xC0, 4, 5, 0xD0, 2, 0x90, 60, 100, 62, 96, 64, 90, 0xE0, 0, 64, 0xB0, 64, 0],
                vec![0xF0, 0x7E, 0x7F, 0x09, 0x01, 0xF7],
            ]
        );
        route.dispatch(6);
        assert_eq!(port.calls.lock().unwrap().last().unwrap(), &[0x80, 60, 64]);
        let stats = route.delivery_stats(6);
        assert_eq!((stats.channel_batches, stats.batched_messages, stats.batch_bytes), (1, 8, 18));
    }

    #[test]
    fn only_a_packet_rejected_before_sending_is_retried_as_short_messages() {
        for outcome in [BatchDelivery::Unsent, BatchDelivery::Uncertain] {
            let port = Arc::new(PacketPort { outcome, calls: Mutex::new(Vec::new()) });
            let route = ExternalRoute::new("packet".to_owned(), Arc::clone(&port) as Arc<dyn MidiPort>);
            let mut sink = ExternalSink::new(Arc::clone(&route));
            for key in 60..68 {
                sink.note_on(0, key, 100);
            }
            route.dispatch(0);
            if outcome == BatchDelivery::Unsent {
                assert_eq!(port.calls.lock().unwrap().len(), 9);
                assert!(!route.has_failed());
                assert!(!route.delivery_stats(0).channel_batch_supported);
            } else {
                assert!(route.has_failed());
                assert_eq!(port.calls.lock().unwrap().len(), 1);
                assert_eq!(route.delivery_stats(0).uncertain_messages, 8);
                route.dispatch(0);
                assert_eq!(port.calls.lock().unwrap().iter().filter(|m| m[0] == 0x80).count(), 8);
            }
        }
    }

    /// Uses the installed Windows synth with a short, quiet chord.
    #[cfg(windows)]
    #[test]
    #[ignore = "requires Maestro KDMAPI 0.2.4 and a configured test WinMM port"]
    fn v141_native_output_smoke() {
        let device = std::env::var("PLUMSPIRIT_TEST_WINMM").expect("a test WinMM port");
        for target in [OutputTarget::Device(device), OutputTarget::Kdmapi] {
            let direct = target == OutputTarget::Kdmapi;
            let port = open_target(&target).expect("open native MIDI output");
            let route = ExternalRoute::for_target(target.clone(), port);
            let mut sink = ExternalSink::new(Arc::clone(&route));
            sink.channel_message(0xB0, 7, 24);
            route.dispatch(0);
            for key in 60..68 {
                sink.note_on(0, key, 48);
            }
            route.dispatch(0);
            std::thread::sleep(Duration::from_millis(120));
            let stats = route.delivery_stats(0);
            let voices = if direct {
                let module = crate::platform::kdmapi_module().unwrap();
                let address = crate::platform::kdmapi_symbol(module, c"GetVoiceCount").unwrap();
                // SAFETY: only the verified Maestro KDMAPI implementation
                // enables the channel batch and exports this u64 statistic.
                assert!(stats.channel_batch_supported);
                let report: unsafe extern "system" fn() -> u64 = unsafe { std::mem::transmute(address) };
                unsafe { report() }
            } else {
                0
            };
            for key in 60..68 {
                sink.note_off(0, key);
            }
            route.dispatch(0);
            route.flush_now();
            let stats = route.delivery_stats(0);
            println!(
                "{} version={} calls={} batches={} batched_messages={} bytes={} active_voices={voices} refusals={} uncertain={}",
                target.label(),
                if direct { crate::platform::kdmapi_probe().unwrap() } else { "WinMM".to_owned() },
                route.sent.load(Ordering::Relaxed),
                stats.channel_batches,
                stats.batched_messages,
                stats.batch_bytes,
                stats.refused,
                stats.uncertain_messages
            );
            assert!(!route.has_failed());
            assert_eq!(stats.refused, 0);
            assert_eq!(stats.uncertain_messages, 0);
            if direct {
                assert!(voices >= 8);
                assert_eq!(stats.batched_messages, 16);
            } else {
                assert_eq!(stats.channel_batches, 0);
            }
        }
    }

    /// A port that records what it was sent (and can fail on demand).
    #[derive(Default)]
    pub struct FakePort {
        pub sent: Mutex<Vec<u32>>,
        pub sysex: Mutex<Vec<Vec<u8>>>,
        pub fail: AtomicBool,
    }

    impl MidiPort for FakePort {
        fn short(&self, msg: u32) -> bool {
            if self.fail.load(Ordering::Relaxed) {
                return false;
            }
            self.sent.lock().unwrap().push(msg);
            true
        }
        fn sysex(&self, bytes: &[u8]) -> bool {
            self.sysex.lock().unwrap().push(bytes.to_vec());
            !self.fail.load(Ordering::Relaxed)
        }
    }

    #[test]
    fn expired_restrike_keeps_the_old_release_and_suppresses_its_own() {
        let port = Arc::new(FakePort::default());
        let route = ExternalRoute::new("test".into(), port.clone());
        let mut sink = ExternalSink::new(route.clone());
        sink.scheduled_note_on(0, 60, 100, 1);
        route.dispatch(0);
        let mut batch = Vec::new();
        sink.set_block(100);
        sink.scheduled_note_on(0, 60, 100, 2);
        // The second strike is skipped. Its off arrives first and must
        // leave the original sounding key alone until release ID 1.
        sink.scheduled_note_off(0, 60, 2);
        route.dispatch_batch(7_000, 96_000, &mut batch, || 7_000);
        assert_ne!(route.lock_out().sounding[0], 0);
        sink.scheduled_note_off(0, 60, 1);
        sink.channel_message(0xB0, 64, 127);
        route.dispatch_batch(7_000, 96_000, &mut batch, || 7_000);
        let stats = route.delivery_stats(7_000);
        assert_eq!(stats.expired_ons, 1);
        assert_eq!(stats.paired_offs, 1);
        assert_eq!(route.lock_out().sounding, [0; 16]);
        assert_eq!(route.sent.load(Ordering::Relaxed), 3);
        assert!(!route.has_failed());
    }

    #[test]
    fn capacity_is_hard_even_for_controls_and_fidelity_reports_exhaustion() {
        let route = ExternalRoute::new("test".into(), Arc::new(FakePort::default()));
        route.set_keep_all(true);
        let mut sink = ExternalSink::new(route.clone());
        for _ in 0..MAX_PENDING {
            sink.channel_message(0xB0, 7, 100);
        }
        assert_eq!(route.pending_len(), MAX_PENDING);
        sink.channel_message(0xB0, 7, 101);
        assert!(route.has_failed());
        assert_eq!(route.pending_len(), 0);
        assert_eq!(route.delivery_stats(0).aborted, MAX_PENDING as u64 + 1);
    }

    #[test]
    fn simulated_device_latencies_keep_time_and_pair_skipped_notes() {
        struct SimPort {
            now: AtomicU64,
            cost: u64,
        }
        impl MidiPort for SimPort {
            fn short(&self, _: u32) -> bool {
                self.now.fetch_add(self.cost, Ordering::Relaxed);
                true
            }
            fn sysex(&self, _: &[u8]) -> bool {
                true
            }
        }
        for delay_us in [0, 5, 10, 100, 1_000] {
            // Model the ring at 1M interleaved samples/s so one sample is
            // one microsecond and every call cost is exactly representable.
            let port = Arc::new(SimPort { now: 0.into(), cost: delay_us });
            let route = ExternalRoute::new("test".into(), port.clone());
            let mut sink = ExternalSink::new(route.clone());
            for i in 0..1_000 {
                sink.set_block(i * 100);
                sink.scheduled_note_on(0, 60, 90, i);
                sink.scheduled_note_off(0, 60, i);
            }
            let mut batch = Vec::new();
            loop {
                let at = route.lock().pending.front().map(|p| p.0);
                let Some(at) = at else { break };
                let now = port.now.fetch_max(at, Ordering::Relaxed).max(at);
                route.dispatch_batch(now, 1_000_000, &mut batch, || port.now.load(Ordering::Relaxed));
            }
            assert_eq!(route.lock_out().sounding, [0; 16]);
            let stats = route.delivery_stats(port.now.load(Ordering::Relaxed));
            assert_eq!(stats.expired_ons, stats.paired_offs);
            assert_eq!(route.sent.load(Ordering::Relaxed) + stats.expired_ons * 2, 2_000);
            assert_eq!(stats.expired_ons == 0, delay_us <= 10, "{delay_us} us");
        }
    }

    #[test]
    fn blocked_sender_does_not_hold_another_route_or_queue_flush() {
        struct GatePort {
            entered: Mutex<Option<std::sync::mpsc::Sender<()>>>,
            resume: Mutex<std::sync::mpsc::Receiver<()>>,
            messages: Mutex<Vec<u32>>,
        }
        impl MidiPort for GatePort {
            fn short(&self, m: u32) -> bool {
                if note_on(m)
                    && let Some(entered) = self.entered.lock().unwrap().take()
                {
                    let _ = entered.send(());
                    let _ = self.resume.lock().unwrap().recv_timeout(Duration::from_secs(3));
                }
                self.messages.lock().unwrap().push(m);
                true
            }
            fn sysex(&self, _: &[u8]) -> bool {
                true
            }
        }
        let (entered, wait) = std::sync::mpsc::channel();
        let (resume, release) = std::sync::mpsc::channel();
        let port = Arc::new(GatePort {
            entered: Mutex::new(Some(entered)),
            resume: Mutex::new(release),
            messages: Mutex::default(),
        });
        let blocked = ExternalRoute::new("blocked".into(), port.clone());
        let other = ExternalRoute::new("other".into(), Arc::new(FakePort::default()));
        let shared = Arc::new(Shared::new(1_024));
        let mut d = Dispatcher::start(&shared, 48_000).unwrap();
        d.set_routes(vec![blocked.clone(), other.clone()]);
        let mut slow = ExternalSink::new(blocked.clone());
        slow.note_on(0, 61, 100);
        slow.note_on(0, 62, 100);
        wait.recv_timeout(Duration::from_secs(1)).unwrap();
        ExternalSink::new(other.clone()).note_on(0, 63, 100);
        let deadline = Instant::now() + Duration::from_secs(1);
        while other.sent.load(Ordering::Relaxed) == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(other.sent.load(Ordering::Relaxed), 1);
        blocked.flush_now();
        assert!(Instant::now() < deadline, "flush waited for the blocked API call");
        resume.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(1);
        let last_release = pack(0xBF, 123, 0);
        while !port.messages.lock().unwrap().contains(&last_release) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        let sent = port.messages.lock().unwrap();
        assert!(sent.contains(&pack(0x80, 61, 64)));
        assert!(!sent.contains(&pack(0x90, 62, 100)));
    }

    #[test]
    fn messages_wait_until_their_audio_is_played() {
        let port = Arc::new(FakePort::default());
        let route = ExternalRoute::new("fake".into(), port.clone());
        let mut sink = ExternalSink::new(Arc::clone(&route));
        sink.set_block(128);
        sink.note_on(0, 60, 100);
        sink.stamp = 256;
        sink.note_off(0, 60);
        route.dispatch(127);
        assert!(port.sent.lock().unwrap().is_empty());
        route.dispatch(128);
        assert_eq!(*port.sent.lock().unwrap(), vec![pack(0x90, 60, 100)]);
        route.dispatch(1_000);
        assert_eq!(port.sent.lock().unwrap().len(), 2);
        assert!(!route.has_pending());
        // B1-0137: sends and the worst delay after a message was due.
        assert_eq!(route.sent.load(Ordering::Relaxed), 2);
        assert_eq!(route.max_lag.load(Ordering::Relaxed), 1_000 - 256);
    }

    /// v0.9 256-Key Mode: a key above 127 never becomes a MIDI message (it would be folded onto key & 127); keys 0–127
    /// are sent as before. L-B06: the output states the transport chip and Audio Settings show.
    #[test]
    fn the_output_status_names_connecting_and_catching_up() {
        let mut st = OutputStatus {
            target: OutputTarget::Kdmapi,
            health: OutputHealth::Connecting,
            dropped: 0,
            sent: 0,
            max_lag_samples: 0,
            waiting: 0,
            delivery: DeliveryStats::default(),
        };
        assert!(st.health_text().starts_with("connecting"));
        assert!(!st.is_warning());
        st.health = OutputHealth::Open;
        st.waiting = CATCHING_UP;
        assert_eq!(st.health_text(), "open · catching up (4096 messages waiting)");
        assert!(!st.is_warning());
    }

    #[test]
    fn keys_above_127_are_never_sent_to_a_midi_output() {
        let port = Arc::new(FakePort::default());
        let route = ExternalRoute::new("fake".into(), port.clone());
        let mut sink = ExternalSink::new(Arc::clone(&route));
        sink.note_on(0, 200, 100);
        sink.note_off(0, 200);
        sink.note_on(0, 255, 100);
        assert!(!route.has_pending());
        sink.note_on(0, 127, 100);
        sink.note_off(0, 127);
        route.dispatch(10);
        assert_eq!(*port.sent.lock().unwrap(), vec![pack(0x90, 127, 100), pack(0x80, 127, 64)]);
    }

    #[test]
    fn flushing_ends_sounding_notes_and_drops_unheard_ones() {
        let port = Arc::new(FakePort::default());
        let route = ExternalRoute::new("fake".into(), port.clone());
        let mut sink = ExternalSink::new(Arc::clone(&route));
        sink.note_on(3, 64, 90);
        route.dispatch(0); // heard
        sink.stamp = 64;
        sink.note_on(3, 67, 90); // never heard
        sink.silence();
        let sent = port.sent.lock().unwrap().clone();
        assert!(sent.contains(&pack(0x83, 64, 64)), "the sounding note ends");
        assert!(!sent.contains(&pack(0x93, 67, 90)), "the unheard note never starts");
        assert!(sent.contains(&pack(0xB3, 123, 0)));
        assert!(!route.has_pending());
    }

    #[test]
    fn a_failing_device_marks_the_route_failed() {
        let port = Arc::new(FakePort::default());
        let route = ExternalRoute::new("fake".into(), port.clone());
        let mut sink = ExternalSink::new(Arc::clone(&route));
        port.fail.store(true, Ordering::Relaxed);
        sink.note_on(0, 60, 100);
        route.dispatch(10);
        assert!(route.has_failed());
    }

    #[test]
    fn reset_brings_channels_to_general_midi_defaults_and_master_volume_is_sysex() {
        let port = Arc::new(FakePort::default());
        let route = ExternalRoute::new("fake".into(), port.clone());
        let mut sink = ExternalSink::new(Arc::clone(&route));
        sink.reset();
        sink.master_volume(8_192);
        route.dispatch(0);
        let sent = port.sent.lock().unwrap().clone();
        assert!(sent.contains(&pack(0xB9, 121, 0)));
        assert!(sent.contains(&pack(0xC9, 0, 0)));
        let sx = port.sysex.lock().unwrap().clone();
        assert_eq!(sx, vec![vec![0xF0, 0x7F, 0x7F, 0x04, 0x01, 0x00, 0x40, 0xF7]]);
    }

    /// B2-F12B: a song's system reset reaches an external output as the message itself, in order with the rest; the
    /// internal-synthesizer default turns it into the General MIDI power-on channel messages.
    #[test]
    fn a_sent_system_reset_is_the_songs_own_sysex_on_an_external_output() {
        let port = Arc::new(FakePort::default());
        let route = ExternalRoute::new("fake".into(), port.clone());
        let mut sink = ExternalSink::new(Arc::clone(&route));
        let gs = [0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x00, 0x7F, 0x00, 0x41, 0xF7];
        sink.note_on(0, 60, 100);
        sink.system_reset(&gs);
        sink.channel_message(0xC0, 5, 0);
        route.dispatch(0);
        assert_eq!(port.sysex.lock().unwrap().clone(), vec![gs.to_vec()]);
        assert!(port.sent.lock().unwrap().contains(&pack(0xC0, 5, 0)));
        // Stop still ends the key the device may hold.
        route.flush_now();
        assert!(port.sent.lock().unwrap().contains(&pack(0x80, 60, 64)));
        // The default (internal synthesizer): channel messages, no voices cut.
        struct Ch(Vec<(u8, u8, u8)>);
        impl SynthSink for Ch {
            fn note_on(&mut self, _: u8, _: u8, _: u8) {}
            fn note_off(&mut self, _: u8, _: u8) {}
            fn channel_message(&mut self, s: u8, a: u8, b: u8) {
                self.0.push((s, a, b));
            }
            fn silence(&mut self) {
                panic!("a reset does not silence");
            }
            fn reset(&mut self) {
                panic!("a reset does not stop voices");
            }
        }
        let mut c = Ch(Vec::new());
        c.system_reset(&gs);
        assert_eq!(c.0.len(), 16 * plumspirit_engine::playback::GM_POWER_ON.len());
        assert!(c.0.contains(&(0xC9, 0, 0)) && c.0.contains(&(0xB0, 121, 0)));
    }

    // ---- KDMAPI stream (B1-0136), with fake OmniMIDI functions ----------------------

    /// What the fake OmniMIDI was asked to do, in order.
    #[derive(Default)]
    struct Omni {
        log: Mutex<Vec<String>>,
        init_fails: AtomicBool,
    }

    impl Omni {
        fn note(&self, s: String) {
            self.log.lock().unwrap().push(s);
        }
        fn log(&self) -> Vec<String> {
            self.log.lock().unwrap().clone()
        }
        fn count(&self, what: &str) -> usize {
            self.log().iter().filter(|l| *l == what).count()
        }
    }

    fn fake_fns(o: &Arc<Omni>, sysex: bool) -> KdmapiFns {
        let (a, b, c, d, e) = (o.clone(), o.clone(), o.clone(), o.clone(), o.clone());
        KdmapiFns {
            init: Box::new(move || {
                a.note("init".into());
                !a.init_fails.load(Ordering::Relaxed)
            }),
            terminate: Box::new(move || {
                b.note("terminate".into());
                true
            }),
            reset: Some(Box::new(move || c.note("reset".into()))),
            send: Box::new(move |m| d.note(format!("{m:06x}"))),
            sysex: sysex.then(|| {
                Box::new(move |bytes: &[u8]| {
                    e.note(format!("sysex {}", bytes.len()));
                    true
                }) as Box<SysexFn>
            }),
            channel_batch: None,
        }
    }

    #[test]
    fn two_routes_share_one_kdmapi_stream_started_once_and_stopped_once() {
        let slot = KdmapiSlot::default();
        let o = Arc::new(Omni::default());
        let a = slot.open(|| Ok(fake_fns(&o, true))).unwrap();
        let mut loads = 0;
        let b = slot
            .open(|| {
                loads += 1;
                Ok(fake_fns(&o, true))
            })
            .unwrap();
        assert!(Arc::ptr_eq(&a, &b));
        assert_eq!(loads, 0, "a running stream is not loaded again");
        assert_eq!(o.count("init"), 1);
        assert!(slot.is_running());
        drop(a);
        assert_eq!(o.count("terminate"), 0, "still used by the second route");
        drop(b);
        assert_eq!(o.log()[o.log().len() - 2..], ["reset", "terminate"]);
        assert!(!slot.is_running());
        // Opening again starts a fresh stream.
        let c = slot.open(|| Ok(fake_fns(&o, true))).unwrap();
        assert_eq!(o.count("init"), 2);
        drop(c);
        assert_eq!(o.count("terminate"), 2);
    }

    #[test]
    fn a_kdmapi_route_ends_its_notes_before_the_stream_resets_and_stops() {
        let slot = KdmapiSlot::default();
        let o = Arc::new(Omni::default());
        let stream = slot.open(|| Ok(fake_fns(&o, true))).unwrap();
        let route = ExternalRoute::for_target(OutputTarget::Kdmapi, stream);
        assert_eq!(route.name, KDMAPI_LABEL);
        let mut sink = ExternalSink::new(Arc::clone(&route));
        sink.note_on(3, 64, 90);
        sink.master_volume(16_383);
        route.dispatch(0);
        drop(sink);
        drop(route); // pause / stop / switch / shutdown all end here
        let log = o.log();
        let on = log.iter().position(|l| l == "5a4093").expect("note-on sent");
        let off = log.iter().position(|l| l == "404083").expect("note-off sent");
        let all_off = log.iter().position(|l| l == "007bb3").expect("All Notes Off");
        let reset = log.iter().position(|l| l == "reset").unwrap();
        let term = log.iter().position(|l| l == "terminate").unwrap();
        assert!(on < off && off < all_off && all_off < reset && reset < term, "{log:?}");
        assert!(log.contains(&"sysex 8".to_owned()), "Master Volume through long data");
    }

    #[test]
    fn a_kdmapi_stream_that_cannot_start_says_why_and_is_not_kept() {
        let slot = KdmapiSlot::default();
        let o = Arc::new(Omni::default());
        o.init_fails.store(true, Ordering::Relaxed);
        let e = slot.open(|| Ok(fake_fns(&o, true))).err().unwrap();
        assert!(e.contains("could not start"), "{e}");
        assert!(!slot.is_running());
        assert_eq!(o.count("terminate"), 0, "nothing to stop");
        let e = slot.open(|| Err("OmniMIDI is not installed.".into())).err().unwrap();
        assert_eq!(e, "OmniMIDI is not installed.");
        // This build (Linux) explains instead of crashing.
        if !cfg!(windows) {
            let e = open_target(&OutputTarget::Kdmapi).err().unwrap();
            assert!(e.contains("Windows"), "{e}");
        }
    }

    #[test]
    fn kdmapi_without_long_data_skips_sysex_without_failing_the_route() {
        let slot = KdmapiSlot::default();
        let o = Arc::new(Omni::default());
        let stream = slot.open(|| Ok(fake_fns(&o, false))).unwrap();
        let route = ExternalRoute::for_target(OutputTarget::Kdmapi, stream.clone());
        let mut sink = ExternalSink::new(Arc::clone(&route));
        sink.master_volume(100);
        sink.master_volume(200);
        sink.note_on(0, 60, 1);
        route.dispatch(0);
        assert!(!route.has_failed());
        assert_eq!(stream.sysex_refused.load(Ordering::Relaxed), 2);
        assert!(o.log().contains(&"013c90".to_owned()), "velocity 1 is sent as 1");
    }

    /// v1.0-Launch L-B02: the device clock interpolates between callbacks, never runs more than half a callback past
    /// the audio taken, and maps positions to due times consistently (no early wake-up after rounding).
    #[test]
    fn the_device_clock_interpolates_between_callbacks_and_stops_at_its_reach() {
        let rate = 96_000; // 48 kHz stereo ring samples per second
        let c = ClockAnchor { read: 10_000, took: 960, nanos: 1_000_000_000 };
        assert_eq!(c.position_at(1_000_000_000, rate), 10_000);
        assert_eq!(c.position_at(1_005_000_000, rate), 10_480); // 5 ms
        assert_eq!(c.position_at(1_015_000_000, rate), 11_440); // capped: 1.5 × took
        assert_eq!(c.position_at(2_000_000_000, rate), 11_440);
        assert_eq!(c.position_at(0, rate), 10_000, "before the anchor");
        for at in [10_000u64, 10_001, 10_480, 10_959, 11_440] {
            let due = c.due_at(at, rate).unwrap();
            assert!(c.position_at(due, rate) >= at, "{at}");
            assert!(c.position_at(due.saturating_sub(20_000), rate) < at || at == 10_000);
        }
        assert_eq!(c.due_at(9_000, rate), Some(1_000_000_000), "late: now");
        assert_eq!(c.due_at(11_441, rate), None, "beyond the reach");
        let silent = ClockAnchor { took: 0, ..c };
        assert_eq!(silent.position_at(2_000_000_000, rate), 10_000, "nothing taken, nothing released");
    }

    /// v1.0-Launch L-B02, the real dispatcher thread: a key every 413.79 frames (145 BPM, 1,920 PPQN, every 40 ticks =
    /// 116 Hz) queued ahead as the worker does, a simulated device publishing its clock every 10 ms (480 frames) like
    /// WASAPI; the port timestamps arrivals. The intervals keep the song's 8.62 ms instead of the device period, and
    /// the rate the port sees is 116 Hz. Bounds are loose for a loaded 2-core test machine; Windows timing is checked
    /// on the owner's PC.
    #[test]
    #[ignore = "measures timing: run it alone on an idle PC"]
    fn the_dispatcher_sends_rapid_notes_at_their_own_times_not_in_device_periods() {
        let shared = Arc::new(super::super::engine::Shared::new(4096));
        #[derive(Default)]
        struct Clocked {
            shared: Mutex<Option<Arc<super::super::engine::Shared>>>,
            at: Mutex<Vec<u64>>,
        }
        impl MidiPort for Clocked {
            fn short(&self, m: u32) -> bool {
                if m & 0xF0 == 0x90 && (m >> 16) & 0x7F > 0 {
                    let now = self.shared.lock().unwrap().as_ref().unwrap().now_nanos();
                    self.at.lock().unwrap().push(now);
                }
                true
            }
            fn sysex(&self, _: &[u8]) -> bool {
                true
            }
        }
        let port = Arc::new(Clocked::default());
        *port.shared.lock().unwrap() = Some(Arc::clone(&shared));
        let route = ExternalRoute::for_target(OutputTarget::Kdmapi, port.clone());
        let mut sink = ExternalSink::new(Arc::clone(&route));
        // 1.5 s of the probe, starting 50 ms in.
        let n = 170u64;
        let frame = |i: u64| 2_400 + (i as f64 * 413.793_103).round() as u64;
        for i in 0..n {
            let f = frame(i);
            sink.set_block(2 * (f / 64 * 64));
            sink.at_offset((f % 64) as u32);
            sink.note_on(0, 46, 100);
            sink.at_offset(((f + 200) % 64) as u32);
            sink.set_block(2 * ((f + 200) / 64 * 64));
            sink.at_offset(((f + 200) % 64) as u32);
            sink.note_off(0, 46);
        }
        let mut disp = Dispatcher::start(&shared, 48_000).unwrap();
        disp.set_routes(vec![Arc::clone(&route)]);
        // The device: a callback every 10 ms takes 480 frames.
        let t0 = shared.now_nanos();
        let mut k = 0u64;
        while frame(n - 1) + 1_000 > k * 480 {
            let due = t0 + k * 10_000_000;
            while shared.now_nanos() < due {
                std::thread::sleep(std::time::Duration::from_micros(200));
            }
            shared.publish_clock(2 * 480 * k, 960);
            k += 1;
        }
        std::thread::sleep(std::time::Duration::from_millis(30));
        drop(disp);
        let at = port.at.lock().unwrap().clone();
        assert_eq!(at.len() as u64, n, "every note sent");
        let mut err: Vec<f64> = at
            .windows(2)
            .zip(0..)
            .map(|(w, i)| {
                let want = (frame(i + 1) - frame(i)) as f64 / 48_000.0 * 1e6;
                ((w[1] as f64 - w[0] as f64) / 1e3 - want).abs()
            })
            .collect();
        err.sort_by(f64::total_cmp);
        let p50 = err[err.len() / 2];
        let p90 = err[err.len() * 9 / 10];
        println!("interval error: p50 {p50:.0} µs, p90 {p90:.0} µs, max {:.0} µs", err[err.len() - 1]);
        assert!(p50 < 400.0, "p50 {p50} µs");
        assert!(p90 < 2_000.0, "p90 {p90} µs (device period 10,000 µs)");
        // Intervals of the device period (the beta2 bursts) are rare.
        let bursts = at
            .windows(2)
            .filter(|w| {
                let d = (w[1] - w[0]) as f64 / 1e3;
                d < 1_000.0 || (d - 10_000.0).abs() < 300.0
            })
            .count();
        assert!(bursts * 10 < at.len(), "{bursts} device-period intervals");
    }

    /// B1-0136 burst stress on PlumSpirit's side of an external output: the real dispatcher thread draining one route
    /// into a counting port. The port's own cost (OmniMIDI's SendDirectData) is not in it (Windows).
    #[test]
    #[ignore]
    fn external_route_burst_cost() {
        use std::time::Instant;
        #[derive(Default)]
        struct Count(AtomicU64);
        impl MidiPort for Count {
            fn short(&self, _: u32) -> bool {
                self.0.fetch_add(1, Ordering::Relaxed);
                true
            }
            fn sysex(&self, _: &[u8]) -> bool {
                true
            }
        }
        let shared = Arc::new(super::super::engine::Shared::new(4096));
        let mut disp = Dispatcher::start(&shared, 48_000).unwrap();
        for burst in [10_000u64, 100_000, 262_144, 1_000_000] {
            let port = Arc::new(Count::default());
            let route = ExternalRoute::for_target(OutputTarget::Kdmapi, port.clone());
            disp.set_routes(vec![Arc::clone(&route)]);
            let mut sink = ExternalSink::new(Arc::clone(&route));
            // One block's worth: every message due at once (the worst case).
            let t0 = Instant::now();
            for i in 0..burst / 2 {
                let key = (i % 128) as u8;
                let ch = ((i / 128) % 16) as u8;
                sink.note_on(ch, key, 100);
                sink.note_off(ch, key);
            }
            let queued = t0.elapsed();
            let dropped = route.dropped.load(Ordering::Relaxed);
            let want = burst - dropped;
            while port.0.load(Ordering::Relaxed) < want {
                std::hint::spin_loop();
            }
            let all = t0.elapsed();
            println!(
                "burst {burst}: queue {:.2} ms, last message sent after {:.2} ms, {:.1} M messages/s, {} note-ons dropped",
                queued.as_secs_f64() * 1e3,
                all.as_secs_f64() * 1e3,
                want as f64 / all.as_secs_f64() / 1e6,
                dropped
            );
            disp.set_routes(Vec::new());
            drop(sink);
            drop(route);
        }
    }
}
