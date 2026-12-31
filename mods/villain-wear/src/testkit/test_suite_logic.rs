//! In-mod scripted test suite, the pure part: script parsing and the step machine. The title side (`test_suite.rs`)
//! runs it on the UI thread once per menu frame, carries out its `Act`s through the same calls the menu makes
//! (`set_takeover_pick`, `push_takeover_cmd`, the App's zone setters) and feeds it what the mod saw: probe events,
//! log lines and the worn items. No keypresses, no screenshots: every check reads the mod's own state.
//!
//! Script (`villain-wear-tests.txt` beside the config, `#` comments, one step per line):
//!
//! ```text
//! test cat gloves first colour
//!   open
//!   pick d33c31b3
//!   expect_event colourway_child within 3000
//!   keep d33c31b3
//!   expect_worn d33c31b3 within 4000
//!   reset
//! ```
//!
//! Steps: `open`, `close`, `wait <ms>`, `pick <item>`, `keep <item>`, `remove <item>`, `undo`, `redo`, `reset`,
//! `refresh`, `zone_row <item> <zone> <row>`, `zone_rgb <item> <zone> <rrggbb>`, `clear_colour <item>`,
//! `action <name>` (a Character-screen button: restore_original, take_off_everything, stay_undressed, ...),
//! `skin_preset <name>` (a Body tab swatch: Porcelain ... Ebony), `skin_reset`,
//! `expect_event <ev> [key=value ...] within <ms>`, `expect_log <text> within <ms>`,
//! `expect_worn <item> within <ms>`, `expect_not_worn <item> within <ms>`, `expect_no_event <ev> for <ms>`,
//! `setting <key> on|off` (a Settings toggle), `size <value>|own` (the Body tab's size),
//! `expect_size copy|player <value> within <ms>` and `expect_size_at_least copy|player <value> for <ms>` (the
//! smallest size the ped's matrices show, read back each frame; no ped shown counts as nothing below), `feet_mark`
//! and `expect_feet_at_mark within <ms>` (the copy's lower foot bone back within 6 cm of its height at the mark).
//! Checks count from the last action step and their limit runs from it too, so several checks can look at what one
//! action caused (`skin_preset Tan`, then `expect_no_event hitch for 1500` and `expect_log skin tone: built within
//! 600`). Items are hex (with or without 0x). A failed step ends its test (the rest of it is skipped, a `reset` is sent
//! so the next test starts from the base look) and the run goes on with the next test.

use std::collections::VecDeque;
use std::fmt::Write as _;

/// Events and log lines kept for the failure report and for matching.
pub const KEEP_SEEN: usize = 256;
/// Lines of recent events written under a failed test.
pub const REPORT_TAIL: usize = 20;
/// Default limit of an `expect_*` without `within`.
pub const DEFAULT_WITHIN_MS: u64 = 2000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Open,
    Close,
    Wait(u64),
    Pick(u32),
    Keep(u32),
    Remove(u32),
    Undo,
    Redo,
    Reset,
    Refresh,
    ZoneRow { item: u32, zone: u8, row: u8 },
    ZoneRgb { item: u32, zone: u8, rgb: [u8; 3] },
    ClearColour(u32),
    SkinPreset(usize),
    SkinReset,
    /// Face control (index into the face list) to a value in hundredths.
    Face(usize, i32),
    FaceReset,
    /// A Character-screen action by its script name (`target_select::action_key`).
    Action(String),
    ExpectEvent { ev: String, kv: Vec<(String, String)>, within: u64 },
    ExpectNoEvent { ev: String, for_ms: u64 },
    ExpectLog { text: String, within: u64 },
    ExpectWorn { item: u32, worn: bool, within: u64 },
    /// A Settings toggle (index into `menu_settings::DEFS`).
    Setting(usize, bool),
    /// The Body tab's whole-body size in hundredths (`None`: the character's own).
    Size(Option<i32>),
    /// The size `who` shows, in hundredths, within the limit.
    ExpectSize { who: Who, v: i32, within: u64 },
    /// `who` never shows a size below `v` (hundredths) for `for_ms`.
    SizeAtLeast { who: Who, v: i32, for_ms: u64 },
    /// Remember the height of the copy's feet now.
    FeetMark,
    /// The copy's feet back at the marked height (within `FEET_EPS_M`) within the limit.
    FeetAtMark { within: u64 },
}

/// Feet match the mark within this: the ankle bone itself sits over the ground by its size share (about 4.5 cm
/// lower at half size).
const FEET_EPS_M: f32 = 0.06;

/// Whose size a size check reads: the menu's preview copy or the played character.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Who {
    Copy,
    Player,
}

/// Sizes match within this (they are written as floats and read back).
const SIZE_EPS: f32 = 0.005;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Test {
    pub name: String,
    pub steps: Vec<(usize, Step)>,
}

/// What the title side does for the machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    Open,
    Close,
    Pick(u32),
    Keep(u32),
    Remove(u32),
    Undo,
    Redo,
    Reset,
    Refresh,
    ZoneRow { item: u32, zone: u8, row: u8 },
    ZoneRgb { item: u32, zone: u8, rgb: [u8; 3] },
    ClearColour(u32),
    SkinPreset(usize),
    SkinReset,
    /// Face control (index into the face list) to a value in hundredths.
    Face(usize, i32),
    FaceReset,
    Action(String),
    Setting(usize, bool),
    Size(Option<i32>),
    /// The run is over: write this report.
    Report(String),
}

fn hex_item(s: &str) -> Option<u32> {
    let s = s.trim_start_matches("0x").trim_start_matches("0X");
    (!s.is_empty() && s.len() <= 8).then(|| u32::from_str_radix(s, 16).ok()).flatten()
}

fn hundredths(s: &str) -> Option<i32> {
    s.parse::<f32>().ok().filter(|v| v.is_finite()).map(|v| (v * 100.0).round() as i32)
}

fn num<T: std::str::FromStr>(s: Option<&str>) -> Option<T> {
    s?.parse().ok()
}

/// `... within <ms>` / `... for <ms>`: the words before the keyword and the number after it.
fn split_limit<'a>(words: &[&'a str], key: &str) -> Option<(Vec<&'a str>, Option<u64>)> {
    match words.iter().position(|w| *w == key) {
        Some(i) => {
            if i + 2 != words.len() {
                return None;
            }
            Some((words[..i].to_vec(), Some(words[i + 1].parse().ok()?)))
        }
        None => Some((words.to_vec(), None)),
    }
}

fn parse_step(line: &str) -> Result<Step, String> {
    let words: Vec<&str> = line.split_whitespace().collect();
    let (cmd, rest) = words.split_first().ok_or("empty")?;
    let one_item = || rest.first().and_then(|w| hex_item(w)).filter(|_| rest.len() == 1).ok_or("needs one hex item");
    let bare = |s: Step| if rest.is_empty() { Ok(s) } else { Err("takes no arguments") };
    let step = match *cmd {
        "open" => bare(Step::Open)?,
        "close" => bare(Step::Close)?,
        "undo" => bare(Step::Undo)?,
        "redo" => bare(Step::Redo)?,
        "reset" => bare(Step::Reset)?,
        "refresh" => bare(Step::Refresh)?,
        "skin_reset" => bare(Step::SkinReset)?,
        "face_reset" => bare(Step::FaceReset)?,
        "action" => {
            let [name] = rest[..] else { return Err("action <name> (restore_original, take_off_everything, ...)".into()) };
            if !cac_ui::target_select::Action::ALL.iter().any(|a| cac_ui::target_select::action_key(*a) == name) {
                return Err(format!("no action `{name}`"));
            }
            Step::Action(name.to_string())
        }
        "face" => {
            let [key, v] = rest[..] else { return Err("face <control> <value>".into()) };
            let i = cac_body_pure::face::find(key).ok_or_else(|| format!("no face control `{key}`"))?;
            let v: f32 = v.parse().map_err(|_| format!("bad face value `{v}`"))?;
            Step::Face(i, (v * 100.0).round() as i32)
        }
        "skin_preset" => {
            let name = rest.first().filter(|_| rest.len() == 1).ok_or("needs one preset name")?;
            Step::SkinPreset(
                cac_body_pure::skin::PRESETS.iter().position(|p| p.name.eq_ignore_ascii_case(name)).ok_or_else(|| format!("no skin preset `{name}`"))?,
            )
        }
        "wait" => Step::Wait(num(rest.first().copied()).filter(|_| rest.len() == 1).ok_or("needs <ms>")?),
        "pick" => Step::Pick(one_item()?),
        "keep" => Step::Keep(one_item()?),
        "remove" => Step::Remove(one_item()?),
        "clear_colour" => Step::ClearColour(one_item()?),
        "zone_row" | "zone_rgb" => {
            if rest.len() != 3 {
                return Err(format!("{cmd} needs <item> <zone> <value>"));
            }
            let item = hex_item(rest[0]).ok_or("bad item")?;
            let zone: u8 = num(Some(rest[1])).ok_or("bad zone")?;
            if *cmd == "zone_row" {
                Step::ZoneRow { item, zone, row: num(Some(rest[2])).ok_or("bad row")? }
            } else {
                let v = u32::from_str_radix(rest[2], 16).ok().filter(|_| rest[2].len() == 6).ok_or("bad rrggbb (no #: it starts a comment)")?;
                Step::ZoneRgb { item, zone, rgb: [(v >> 16) as u8, (v >> 8) as u8, v as u8] }
            }
        }
        "expect_event" => {
            let (w, within) = split_limit(rest, "within").ok_or("bad `within <ms>`")?;
            let (ev, kvs) = w.split_first().ok_or("needs <ev>")?;
            let mut kv = Vec::new();
            for p in kvs {
                let (k, v) = p.split_once('=').ok_or("fields are key=value")?;
                kv.push((k.to_string(), v.to_string()));
            }
            Step::ExpectEvent { ev: ev.to_string(), kv, within: within.unwrap_or(DEFAULT_WITHIN_MS) }
        }
        "expect_no_event" => {
            let (w, for_ms) = split_limit(rest, "for").ok_or("bad `for <ms>`")?;
            if w.len() != 1 {
                return Err("expect_no_event <ev> for <ms>".into());
            }
            Step::ExpectNoEvent { ev: w[0].to_string(), for_ms: for_ms.ok_or("needs `for <ms>`")? }
        }
        "expect_log" => {
            let (w, within) = split_limit(rest, "within").ok_or("bad `within <ms>`")?;
            if w.is_empty() {
                return Err("needs <text>".into());
            }
            Step::ExpectLog { text: w.join(" "), within: within.unwrap_or(DEFAULT_WITHIN_MS) }
        }
        "setting" => {
            let [key, v] = rest[..] else { return Err("setting <key> on|off".into()) };
            let i = cac_core::menu_settings::DEFS.iter().position(|d| d.key == key).ok_or_else(|| format!("no setting `{key}`"))?;
            Step::Setting(i, match v {
                "on" => true,
                "off" => false,
                _ => return Err("setting <key> on|off".into()),
            })
        }
        "size" => {
            let [v] = rest[..] else { return Err("size <value>|own".into()) };
            Step::Size(if v == "own" { None } else { Some(hundredths(v).ok_or_else(|| format!("bad size `{v}`"))?) })
        }
        "expect_size" | "expect_size_at_least" => {
            let key = if *cmd == "expect_size" { "within" } else { "for" };
            let (w, limit) = split_limit(rest, key).ok_or(format!("bad `{key} <ms>`"))?;
            let [who, v] = w[..] else { return Err(format!("{cmd} copy|player <value> {key} <ms>")) };
            let who = match who {
                "copy" => Who::Copy,
                "player" => Who::Player,
                _ => return Err(format!("{cmd}: copy or player, not `{who}`")),
            };
            let v = hundredths(v).ok_or_else(|| format!("bad size `{v}`"))?;
            if *cmd == "expect_size" {
                Step::ExpectSize { who, v, within: limit.unwrap_or(DEFAULT_WITHIN_MS) }
            } else {
                Step::SizeAtLeast { who, v, for_ms: limit.ok_or("needs `for <ms>`")? }
            }
        }
        "feet_mark" => bare(Step::FeetMark)?,
        "expect_feet_at_mark" => {
            let (w, within) = split_limit(rest, "within").ok_or("bad `within <ms>`")?;
            if !w.is_empty() {
                return Err("expect_feet_at_mark within <ms>".into());
            }
            Step::FeetAtMark { within: within.unwrap_or(DEFAULT_WITHIN_MS) }
        }
        "expect_worn" | "expect_not_worn" => {
            let (w, within) = split_limit(rest, "within").ok_or("bad `within <ms>`")?;
            let item = w.first().and_then(|s| hex_item(s)).filter(|_| w.len() == 1).ok_or("needs one hex item")?;
            Step::ExpectWorn { item, worn: *cmd == "expect_worn", within: within.unwrap_or(DEFAULT_WITHIN_MS) }
        }
        _ => return Err(format!("unknown step `{cmd}`")),
    };
    Ok(step)
}

/// Parses a script: the tests, or every bad line (`line N: why`) so a typo never runs half a suite.
pub fn parse(text: &str) -> Result<Vec<Test>, Vec<String>> {
    let mut tests: Vec<Test> = Vec::new();
    let mut errs = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let n = i + 1;
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if let Some(name) = line.strip_prefix("test ").or((line == "test").then_some("")) {
            let name = name.trim();
            tests.push(Test { name: if name.is_empty() { format!("test at line {n}") } else { name.to_string() }, steps: Vec::new() });
            continue;
        }
        match (parse_step(line), tests.last_mut()) {
            (Ok(s), Some(t)) => t.steps.push((n, s)),
            (Ok(_), None) => errs.push(format!("line {n}: step before the first `test`")),
            (Err(e), _) => errs.push(format!("line {n}: {e}")),
        }
    }
    if tests.is_empty() && errs.is_empty() {
        errs.push("no tests".into());
    }
    if errs.is_empty() { Ok(tests) } else { Err(errs) }
}

#[derive(Clone, Debug)]
struct Seen {
    at: u64,
    ev: String,
    kv: Vec<(String, String)>,
    /// A log line (`ev` holds the text) rather than a probe event.
    log: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub name: String,
    pub ms: u64,
    /// None = passed; else `line N: why` and the recent events.
    pub failure: Option<(String, Vec<String>)>,
}

/// The step machine. Feed it with `observe_*`, step it with `tick` once per menu frame.
pub struct Runner {
    tests: Vec<Test>,
    test: usize,
    step: usize,
    step_at: Option<u64>,
    test_at: u64,
    /// When the last action step ran (the test's start before the first): checks count from here.
    act_at: u64,
    seen: VecDeque<Seen>,
    worn: Vec<u32>,
    /// The sizes the copy and the player show now (read back each frame).
    sizes: (Option<f32>, Option<f32>),
    /// The copy's feet now (world height) and the height marked by `feet_mark`.
    feet: Option<f32>,
    mark: Option<f32>,
    done: Vec<Outcome>,
    finished: bool,
}

impl Runner {
    pub fn new(tests: Vec<Test>) -> Self {
        Self {
            tests,
            test: 0,
            step: 0,
            step_at: None,
            test_at: 0,
            act_at: 0,
            seen: VecDeque::new(),
            worn: Vec::new(),
            sizes: (None, None),
            feet: None,
            mark: None,
            done: Vec::new(),
            finished: false,
        }
    }

    fn push_seen(&mut self, s: Seen) {
        if self.seen.len() == KEEP_SEEN {
            self.seen.pop_front();
        }
        self.seen.push_back(s);
    }

    pub fn observe_event(&mut self, now: u64, ev: &str, kv: &[(&str, String)]) {
        self.push_seen(Seen { at: now, ev: ev.to_string(), kv: kv.iter().map(|(k, v)| ((*k).to_string(), v.clone())).collect(), log: false });
    }

    pub fn observe_log(&mut self, now: u64, line: &str) {
        self.push_seen(Seen { at: now, ev: line.to_string(), kv: Vec::new(), log: true });
    }

    pub fn observe_worn(&mut self, items: impl IntoIterator<Item = u32>) {
        self.worn = items.into_iter().collect();
    }

    /// The sizes the copy and the player show now (`None`: no such ped, or not readable).
    pub fn observe_sizes(&mut self, copy: Option<f32>, player: Option<f32>) {
        self.sizes = (copy, player);
    }

    pub fn observe_feet(&mut self, z: Option<f32>) {
        self.feet = z;
    }

    fn size_of(&self, who: Who) -> Option<f32> {
        match who {
            Who::Copy => self.sizes.0,
            Who::Player => self.sizes.1,
        }
    }

    pub fn finished(&self) -> bool {
        self.finished
    }

    fn since(&self, t: u64) -> impl Iterator<Item = &Seen> {
        self.seen.iter().filter(move |s| s.at >= t)
    }

    fn event_matches(s: &Seen, ev: &str, kv: &[(String, String)]) -> bool {
        !s.log && s.ev == ev && kv.iter().all(|(k, v)| s.kv.iter().any(|(sk, sv)| sk == k && sv == v))
    }

    fn tail(&self) -> Vec<String> {
        let skip = self.seen.len().saturating_sub(REPORT_TAIL);
        self.seen
            .iter()
            .skip(skip)
            .map(|s| {
                if s.log {
                    format!("{:>8} log {}", s.at, s.ev)
                } else {
                    let kv: Vec<String> = s.kv.iter().map(|(k, v)| format!("{k}={v}")).collect();
                    format!("{:>8} ev={} {}", s.at, s.ev, kv.join(" "))
                }
            })
            .collect()
    }

    fn end_test(&mut self, now: u64, failure: Option<String>) {
        let t = &self.tests[self.test];
        let failure = failure.map(|f| (f, self.tail()));
        self.done.push(Outcome { name: t.name.clone(), ms: now.saturating_sub(self.test_at), failure });
        self.test += 1;
        self.step = 0;
        self.step_at = None;
    }

    /// One menu frame. Returns what to do now; at most one action step runs per frame so each is seen by the title
    /// before the next.
    pub fn tick(&mut self, now: u64) -> Vec<Act> {
        let mut acts = Vec::new();
        if self.finished {
            return acts;
        }
        loop {
            let Some(t) = self.tests.get(self.test) else {
                self.finished = true;
                acts.push(Act::Report(self.report()));
                return acts;
            };
            if self.step == 0 && self.step_at.is_none() {
                self.test_at = now;
                self.act_at = now;
            }
            let Some((line, step)) = t.steps.get(self.step).cloned() else {
                self.end_test(now, None);
                continue;
            };
            let started = *self.step_at.get_or_insert(now);
            let waited = now.saturating_sub(started);
            let from = self.act_at;
            let since_act = now.saturating_sub(from);
            let fail = |why: String| Some(format!("line {line}: {why}"));
            let (done, failure, act) = match &step {
                Step::Open => (true, None, Some(Act::Open)),
                Step::Close => (true, None, Some(Act::Close)),
                Step::Pick(i) => (true, None, Some(Act::Pick(*i))),
                Step::Keep(i) => (true, None, Some(Act::Keep(*i))),
                Step::Remove(i) => (true, None, Some(Act::Remove(*i))),
                Step::Undo => (true, None, Some(Act::Undo)),
                Step::Redo => (true, None, Some(Act::Redo)),
                Step::Reset => (true, None, Some(Act::Reset)),
                Step::Refresh => (true, None, Some(Act::Refresh)),
                Step::ZoneRow { item, zone, row } => (true, None, Some(Act::ZoneRow { item: *item, zone: *zone, row: *row })),
                Step::ZoneRgb { item, zone, rgb } => (true, None, Some(Act::ZoneRgb { item: *item, zone: *zone, rgb: *rgb })),
                Step::ClearColour(i) => (true, None, Some(Act::ClearColour(*i))),
                Step::SkinPreset(p) => (true, None, Some(Act::SkinPreset(*p))),
                Step::SkinReset => (true, None, Some(Act::SkinReset)),
                Step::Face(i, v) => (true, None, Some(Act::Face(*i, *v))),
                Step::FaceReset => (true, None, Some(Act::FaceReset)),
                Step::Action(name) => (true, None, Some(Act::Action(name.clone()))),
                Step::Setting(i, on) => (true, None, Some(Act::Setting(*i, *on))),
                Step::Size(v) => (true, None, Some(Act::Size(*v))),
                Step::ExpectSize { who, v, within } => {
                    let shown = self.size_of(*who);
                    let ok = shown.is_some_and(|s| (s - *v as f32 / 100.0).abs() < SIZE_EPS);
                    let late = !ok && since_act >= *within;
                    (ok || late, late.then(|| fail(format!("{who:?} shows {shown:?}, not {:.2}, after {within} ms", *v as f32 / 100.0))).flatten(), None)
                }
                Step::FeetMark => match self.feet {
                    Some(z) => {
                        self.mark = Some(z);
                        (true, None, None)
                    }
                    None => (true, fail("the copy's feet cannot be read".into()), None),
                },
                Step::FeetAtMark { within } => {
                    let (feet, mark) = (self.feet, self.mark);
                    let ok = matches!((feet, mark), (Some(f), Some(m)) if (f - m).abs() < FEET_EPS_M);
                    let late = !ok && since_act >= *within;
                    (ok || late, late.then(|| fail(format!("feet at {feet:?}, marked {mark:?}, after {within} ms"))).flatten(), None)
                }
                Step::SizeAtLeast { who, v, for_ms } => match self.size_of(*who) {
                    Some(s) if s < *v as f32 / 100.0 - SIZE_EPS => (true, fail(format!("{who:?} showed {s:.3}, below {:.2}, {since_act} ms in", *v as f32 / 100.0)), None),
                    _ => (since_act >= *for_ms, None, None),
                },
                Step::Wait(ms) => (waited >= *ms, None, None),
                Step::ExpectEvent { ev, kv, within } => {
                    let hit = self.since(from).any(|s| s.at <= from + within && Self::event_matches(s, ev, kv));
                    let late = !hit && since_act >= *within;
                    (hit || late, late.then(|| fail(format!("no ev={ev} within {within} ms"))).flatten(), None)
                }
                Step::ExpectNoEvent { ev, for_ms } => {
                    let hit = self.since(from).find(|s| Self::event_matches(s, ev, &[])).map(|s| s.at - from);
                    match hit {
                        Some(at) => (true, fail(format!("ev={ev} came {at} ms in")), None),
                        None => (since_act >= *for_ms, None, None),
                    }
                }
                Step::ExpectLog { text, within } => {
                    let hit = self.since(from).any(|s| s.at <= from + within && s.log && s.ev.contains(text.as_str()));
                    let late = !hit && since_act >= *within;
                    (hit || late, late.then(|| fail(format!("no log line with `{text}` within {within} ms"))).flatten(), None)
                }
                Step::ExpectWorn { item, worn, within } => {
                    let ok = self.worn.contains(item) == *worn;
                    let late = !ok && since_act >= *within;
                    let what = if *worn { "not worn" } else { "still worn" };
                    (ok || late, late.then(|| fail(format!("{item:08x} {what} after {within} ms"))).flatten(), None)
                }
            };
            if let Some(a) = act {
                acts.push(a);
                self.act_at = now;
            }
            if !done {
                return acts;
            }
            if let Some(f) = failure {
                acts.push(Act::Reset);
                self.end_test(now, Some(f));
                return acts;
            }
            self.step += 1;
            self.step_at = None;
            if !acts.is_empty() {
                return acts; // one action per frame
            }
        }
    }

    pub fn outcomes(&self) -> &[Outcome] {
        &self.done
    }

    pub fn report(&self) -> String {
        let passed = self.done.iter().filter(|o| o.failure.is_none()).count();
        let mut s = format!("Villain Wear test suite: {passed}/{} passed\n", self.done.len());
        for o in &self.done {
            match &o.failure {
                None => {
                    let _ = writeln!(s, "PASS  {}  ({} ms)", o.name, o.ms);
                }
                Some((why, tail)) => {
                    let _ = writeln!(s, "FAIL  {}  ({} ms): {why}", o.name, o.ms);
                    for l in tail {
                        let _ = writeln!(s, "        {l}");
                    }
                }
            }
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCRIPT: &str = "
# cat gloves
test gloves
  open
  pick 0xd33c31b3
  expect_event colourway_child item=d33c31b3 within 3000
  keep d33c31b3
  expect_worn d33c31b3 within 100
";

    /// The overnight runtime smoke script (tools/overnight) must parse, or the unattended run tests nothing.
    #[test]
    fn overnight_smoke_script_parses() {
        let tests = parse(include_str!("../../tools/overnight/villain-wear-tests.txt")).expect("overnight script parses");
        assert!(tests.len() >= 3, "{} tests", tests.len());
    }

    #[test]
    fn action_steps_take_only_known_names() {
        let t = parse("test a\n  action restore_original\n  action take_off_everything\n").expect("known actions");
        assert_eq!(t[0].steps[0].1, Step::Action("restore_original".into()));
        assert!(parse("test a\n  action restore_everything\n").is_err());
        assert!(parse("test a\n  action\n").is_err());
    }

    fn run_to_end(r: &mut Runner, from: u64, step: u64, until: u64) -> Vec<Act> {
        let mut all = Vec::new();
        let mut t = from;
        while t <= until && !r.finished() {
            all.extend(r.tick(t));
            t += step;
        }
        all
    }

    /// Size checks read what the ped shows each frame: `expect_size` waits for the value, `expect_size_at_least` fails
    /// at the first frame below it (no ped shown is nothing below), and both count from the last action.
    #[test]
    fn size_checks_pass_on_the_read_back_size_and_fail_on_one_frame_below() {
        let script = "test small\n  setting experimental_sliders on\n  size 0.5\n  expect_size copy 0.5 within 100\n  expect_size_at_least player 0.8 for 50\n";
        let mut r = Runner::new(parse(script).unwrap());
        let on = cac_core::menu_settings::EXPERIMENTAL_SLIDERS;
        assert_eq!(r.tick(0), vec![Act::Setting(on, true)]);
        assert_eq!(r.tick(16), vec![Act::Size(Some(50))]);
        r.observe_sizes(Some(0.8), Some(1.0));
        assert!(r.tick(32).is_empty(), "the copy still at the floor");
        r.observe_sizes(Some(0.5004), Some(1.0));
        assert!(r.tick(48).is_empty(), "now the player for 50 ms");
        r.observe_sizes(Some(0.5), None);
        let acts = r.tick(70);
        assert!(matches!(acts.as_slice(), [Act::Report(s)] if s.starts_with("Villain Wear test suite: 1/1 passed")), "{acts:?}");
        // one frame below the floor fails at once; a copy that never gets there fails at its limit
        let mut r = Runner::new(parse(script).unwrap());
        r.tick(0);
        r.tick(16);
        r.observe_sizes(Some(0.5), Some(0.79));
        assert!(matches!(r.tick(20).as_slice(), [Act::Reset]), "the player below 0.80 for one frame");
        assert!(r.outcomes()[0].failure.as_ref().is_some_and(|(f, _)| f.starts_with("line 5:")));
        let mut r = Runner::new(parse(script).unwrap());
        r.tick(0);
        r.tick(16);
        r.observe_sizes(Some(0.8), Some(1.0));
        assert!(r.tick(100).is_empty());
        assert!(matches!(r.tick(117).as_slice(), [Act::Reset]));
        assert!(r.outcomes()[0].failure.as_ref().is_some_and(|(f, _)| f.starts_with("line 4:")));
        assert_eq!(parse("test\nsize own").unwrap()[0].steps[0].1, Step::Size(None));
        // feet: marked, then back within 6 cm of the mark (floating half a metre up fails at the limit)
        let mut r = Runner::new(parse("test feet\n  feet_mark\n  size 0.5\n  expect_feet_at_mark within 100\n").unwrap());
        r.observe_feet(Some(10.0));
        assert_eq!(r.tick(0), vec![Act::Size(Some(50))], "marked, then the size");
        r.observe_feet(Some(10.5));
        r.tick(16);
        assert!(r.tick(50).is_empty(), "floating: still waiting");
        r.observe_feet(Some(10.04));
        assert!(matches!(r.tick(60).as_slice(), [Act::Report(s)] if s.contains("1/1 passed")));
        let mut r = Runner::new(parse("test feet\n  feet_mark\n").unwrap());
        assert!(matches!(r.tick(0).as_slice(), [Act::Reset]), "no feet to mark");
        for bad in ["setting no_such_key on", "setting experimental_sliders maybe", "size big", "expect_size npc 0.5 within 9", "expect_size_at_least copy 0.8"] {
            assert!(parse(&format!("test\n{bad}")).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_script_parses_into_tests_and_steps() {
        let t = parse(SCRIPT).unwrap();
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].name, "gloves");
        assert_eq!(t[0].steps[1].1, Step::Pick(0xd33c_31b3));
        assert_eq!(
            t[0].steps[2].1,
            Step::ExpectEvent { ev: "colourway_child".into(), kv: vec![("item".into(), "d33c31b3".into())], within: 3000 }
        );
        assert_eq!(parse("test\nzone_rgb a839d1ac 1 e90000").unwrap()[0].steps[0].1, Step::ZoneRgb { item: 0xa839_d1ac, zone: 1, rgb: [0xe9, 0, 0] });
    }

    #[test]
    fn the_shipped_script_parses() {
        let t = parse(include_str!("../../testkit/villain-wear-tests.txt")).unwrap();
        assert!(t.len() >= 4);
    }

    #[test]
    fn every_bad_line_is_reported_and_nothing_runs() {
        let e = parse("pick 1\ntest a\n  pick zz\n  wait\n  fly\n  expect_event x within\n").unwrap_err();
        assert_eq!(e.len(), 5, "{e:?}");
        assert!(e[0].starts_with("line 1:"));
        assert!(e[4].starts_with("line 6:"));
        assert_eq!(parse("# nothing\n").unwrap_err(), vec!["no tests".to_string()]);
    }

    #[test]
    fn a_passing_test_runs_its_actions_one_per_frame_and_reports_pass() {
        let mut r = Runner::new(parse(SCRIPT).unwrap());
        assert_eq!(r.tick(0), vec![Act::Open]);
        assert_eq!(r.tick(16), vec![Act::Pick(0xd33c_31b3)]);
        assert!(r.tick(32).is_empty(), "waits for the event");
        r.observe_event(40, "colourway_child", &[("item", "d33c31b3".into())]);
        assert_eq!(r.tick(48), vec![Act::Keep(0xd33c_31b3)]);
        r.observe_worn([0xd33c_31b3]);
        let acts = r.tick(64);
        assert!(matches!(acts.as_slice(), [Act::Report(s)] if s.starts_with("Villain Wear test suite: 1/1 passed")), "{acts:?}");
        assert!(r.finished());
    }

    #[test]
    fn a_late_event_fails_the_test_resets_and_the_next_test_still_runs() {
        let script = format!("{SCRIPT}\ntest second\n  wait 10\n");
        let mut r = Runner::new(parse(&script).unwrap());
        r.observe_event(0, "noise", &[]);
        let acts = run_to_end(&mut r, 0, 16, 10_000);
        assert!(acts.contains(&Act::Reset));
        let o = r.outcomes();
        assert_eq!(o.len(), 2);
        let (why, tail) = o[0].failure.as_ref().unwrap();
        assert_eq!(why, "line 6: no ev=colourway_child within 3000 ms");
        assert!(tail.iter().any(|l| l.contains("ev=noise")));
        assert!(o[1].failure.is_none());
        assert!(r.report().contains("FAIL  gloves") && r.report().contains("PASS  second"));
    }

    #[test]
    fn an_event_from_before_the_last_action_does_not_count() {
        let mut r = Runner::new(parse("test a\n  wait 10\n  undo\n  expect_event x within 50\n").unwrap());
        assert!(r.tick(0).is_empty());
        r.observe_event(5, "x", &[]);
        assert_eq!(r.tick(10), vec![Act::Undo]);
        run_to_end(&mut r, 20, 10, 1000);
        assert!(r.outcomes()[0].failure.is_some());
    }

    #[test]
    fn a_face_step_names_its_control() {
        let t = parse("test face\n  face head_w 0.3\n  face_reset\n").unwrap();
        let i = cac_body_pure::face::find("head_w").unwrap();
        assert_eq!(t[0].steps[0].1, Step::Face(i, 30));
        assert_eq!(t[0].steps[1].1, Step::FaceReset);
        assert!(parse("test\n  face nose_x 1\n").unwrap_err()[0].contains("no face control `nose_x`"));
        let mut r = Runner::new(t);
        assert_eq!(r.tick(0), vec![Act::Face(i, 30)]);
    }

    #[test]
    fn two_checks_look_at_what_one_skin_pick_caused() {
        let script = "test skin\n  skin_preset tan\n  expect_no_event hitch for 100\n  expect_log skin tone: built within 600\n";
        let t = parse(script).unwrap();
        assert_eq!(t[0].steps[0].1, Step::SkinPreset(6));
        assert!(parse("test\n  skin_preset Mauve\n").unwrap_err()[0].contains("no skin preset `Mauve`"));
        let mut r = Runner::new(t);
        assert_eq!(r.tick(0), vec![Act::SkinPreset(6)]);
        r.observe_log(40, "skin tone: built ped 0x1 model 0x2 tone 40 warmth 30");
        run_to_end(&mut r, 16, 16, 1000);
        assert!(r.outcomes()[0].failure.is_none(), "{}", r.report());
        // the hang: the build only lands after a hitch
        let mut r = Runner::new(parse(script).unwrap());
        r.tick(0);
        r.observe_event(30, "hitch", &[("frame_ms", "1034".into())]);
        run_to_end(&mut r, 16, 16, 1000);
        assert_eq!(r.outcomes()[0].failure.as_ref().unwrap().0, "line 3: ev=hitch came 30 ms in");
        // a build that lands past the limit fails even when the check runs later
        let mut r = Runner::new(parse(script).unwrap());
        r.tick(0);
        r.observe_log(900, "skin tone: built ped 0x1 model 0x2 tone 40 warmth 30");
        run_to_end(&mut r, 16, 16, 2000);
        assert_eq!(r.outcomes()[0].failure.as_ref().unwrap().0, "line 4: no log line with `skin tone: built` within 600 ms");
    }

    #[test]
    fn expect_no_event_fails_on_the_event_and_passes_after_the_window() {
        let mut r = Runner::new(parse("test a\n  expect_no_event hang for 100\n").unwrap());
        r.tick(0);
        r.observe_event(30, "hang", &[]);
        r.tick(40);
        assert_eq!(r.outcomes()[0].failure.as_ref().unwrap().0, "line 2: ev=hang came 30 ms in");
        let mut r = Runner::new(parse("test a\n  expect_no_event hang for 100\n").unwrap());
        run_to_end(&mut r, 0, 16, 1000);
        assert!(r.outcomes()[0].failure.is_none());
    }

    #[test]
    fn log_lines_match_by_text_and_not_as_events() {
        let mut r = Runner::new(parse("test a\n  expect_log skin tone hooked within 100\n").unwrap());
        r.tick(0);
        r.observe_event(5, "skin tone hooked", &[]);
        r.observe_log(6, "12:00  skin tone hooked in 3 ms");
        r.tick(10);
        assert!(r.outcomes()[0].failure.is_none());
    }
}
