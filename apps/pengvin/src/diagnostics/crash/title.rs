use std::fmt::Write;
use std::time::Duration;

use pengvin_core::diagnostics::crash::Target;
use pengvin_linux::crash::external::{Host, Operation};
use pengvin_linux::mem::SPACE;
use pengvin_loader::TitleFrames;
use pengvin_profile::unwind::{RSP, Registers};

use super::modules::{Code, Modules};
use super::process::{Memory, Region, within};
use crate::run::plan::GAME_EXE;

const TIMESTAMP: u32 = 1_794_606_036;
const RAX: usize = 0;
const RCX: usize = 1;
const RSI: usize = 6;
const RDI: usize = 7;
const NAMES: [&str; 16] = [
    "rax", "rcx", "rdx", "rbx", "rsp", "rbp", "rsi", "rdi", "r8", "r9", "r10", "r11", "r12", "r13",
    "r14", "r15",
];
const FIELD_WITHIN: u64 = 1 << 16;
const NOTE_BYTES: usize = 160;

const FREE_REFUSED: u64 = 0x3bf4;

const NODE_UPDATE: u64 = 0xc_7b00;
const NODE_UPDATED: u64 = 0xc_7b14;
const TREE_UPDATE: u64 = 0x4f6_23a0;
const TREE_SLOT: u64 = 0x10;

const BUILDS: [u64; 2] = [0xad_3e90, 0xdd_17f0];
const BUILT: u64 = 0x8;
const BUILT_TAG: u64 = 0xf;
const MODEL: u64 = 0x20;
const MODEL_INDEX: u64 = 0x5c;
const NO_MODEL: u32 = 0x3f_ffff;
const MODELS: u64 = 0x76d_5c98;
const MODELS_STRIDE: u64 = 0x76d_5ca0;
const MODELS_USED: u64 = 0x76d_5cc0;
const MODEL_KEY: u64 = 0x60;
const PLAYER: u64 = 0xab5_6e38;

const STREAMED: u64 = 0x9e1_dac0;
const STREAMED_SIZE: u64 = 0x8;
const STREAMED_ON_CARD: u64 = 0x10;

const TASK_POOL: u64 = 0x9fe_efc0;
const POOL_SIZE: u64 = 0x8;
const POOL_COUNT: u64 = 0xc;
const POOL_STATES: u64 = 0x28;
const POOL_LIVE: u64 = 0x30;

const MAP_TYPE_REFUSED: u64 = 0x524_8f91;
const MAP_TYPES: [(u64, &str); 3] = [
    (0x98f_14d0, "map types"),
    (0x98f_14d8, "interiors"),
    (0x98f_14e0, "timed types"),
];
const MAP_FILES_KEPT: u64 = 0x7c2_1ba4;
const POOL_USED: u64 = 0x10;

const AT_POOL_EMPTY: u64 = 0x4f3_fc13;
const AT_POOL: u64 = 0x8f2_37c8;
const AT_POOL_HEAD: u64 = 0x18;
const AT_POOL_COUNT: u64 = 0x24;
const AT_POOL_RETURNS: u64 = 0x8fc_0168;
const AT_POOL_RETURNS_SIDE: u64 = 0x8fc_0170;
const AT_POOL_RETURNED: u64 = 0x8fc_0178;

const ASYNC_JOB_POOL_EXHAUSTED: u64 = 0x5_4a19;
const ASYNC_JOB_POOLS: [(u64, &str); 2] = [
    (0x764_a8f0, "async jobs"),
    (0x98f_14e8, "async job fences"),
];

/// Where the title stops for a pool that has no place left or no memory, the pool, and what it holds.
const REFUSED_POOLS: [(&[u64], u64, &str); 2] = [
    (&[0x44f_2bbc, 0x44f_2c64], 0xab5_6668, "script tasks"),
    (&[0xb4_6f7c], 0x78a_94e8, "clothing entries"),
];

/// Where the audio mixer reads, through an effect's class, the function it asks the effect with, and where it calls
/// that function. `rcx` is the effect, `rdi` its slot in the mix group at `rsi`. Beside each slot the group keeps
/// what the effect had at +0x1c when the slot was filled (+0x7bb0e), and 0x12 once the slot is cleared (+0x7ad49).
const EFFECT_ASKED: [u64; 2] = [0x4e5_984b, 0x4e5_9880];
const EFFECT_SLOTS: u64 = 36;
const EFFECT_TYPES: u64 = 0x360;

const INTERPRET: u64 = 0x3de_2550;
const INTERPRET_THREAD: u64 = 0x58;
const THREAD_INSTANCE: u64 = 0x8;
const THREAD_CALL: u64 = 0x48;
const THREAD_FIRST_CALL: u64 = 0x50;
const INSTANCE_PROGRAM: u64 = 0x270;
const CALL: u64 = 0x38;
const CALL_PROGRAM: u64 = 0x8;
const CALLS: u64 = 4;
const PROGRAM_NAME: u64 = 0x10;
const PROGRAM_MARK: u64 = 0x24;
const PROGRAM_CODE: u64 = 0xe8;
const LONGEST_PROGRAM: u64 = 1 << 24;

pub struct Title<'a> {
    base: u64,
    image: &'a TitleFrames,
    modules: &'a Modules,
    regions: &'a [Region],
    memory: Memory,
    frames: &'a [Registers],
    host: &'a Host,
    when: Duration,
}

impl<'a> Title<'a> {
    pub fn of(
        pid: i32,
        modules: &'a Modules,
        regions: &'a [Region],
        frames: &'a [Registers],
        host: &'a Host,
        when: Duration,
    ) -> Option<Self> {
        let (base, image) = modules.all().iter().find_map(|module| match &module.code {
            Code::Title(image) if module.name == GAME_EXE => Some((module.start, image)),
            _ => None,
        })?;
        (image.timestamp() == TIMESTAMP).then_some(())?;
        Some(Self {
            base,
            image,
            modules,
            regions,
            memory: Memory::of(pid)?,
            frames,
            host,
            when,
        })
    }

    pub fn notes(&self, mod_archives: bool, reached: Option<u64>) -> Vec<String> {
        let mut notes = self.freed();
        notes.extend(self.updated());
        notes.extend(self.map_types());
        notes.extend(self.async_jobs());
        if notes.is_empty() {
            notes.extend(self.held(reached));
        }
        notes.extend(self.refused_pool());
        notes.extend(self.effect());
        notes.extend(self.built());
        notes.extend(self.at_pool());
        notes.extend(self.script(mod_archives));
        notes
    }

    fn offset(&self, at: u64) -> Option<u64> {
        self.image.holds(at).then(|| at - self.base)
    }

    fn function(&self, index: usize) -> Option<u64> {
        let rip = self.frames.get(index)?.rip;
        let within = if index == 0 { rip } else { rip.checked_sub(1)? };
        self.image
            .function(within)
            .map(|(begin, _)| u64::from(begin))
    }

    fn task(&self, at: u64) -> Option<String> {
        let pool = self.memory.u64(self.base + TASK_POOL, 0)?;
        let into = at.checked_sub(self.memory.u64(pool, 0)?)?;
        let size = u64::from(self.memory.u32(pool, POOL_SIZE)?);
        let count = u64::from(self.memory.u32(pool, POOL_COUNT)?);
        let index = into.checked_div(size).filter(|&index| index < count)?;
        let live = self.memory.u32(pool, POOL_LIVE)?;
        let state = self
            .memory
            .u32(self.memory.u64(pool, POOL_STATES)?, 4 * index)?;
        let state = if state & live == live { "live" } else { "free" };
        Some(match into % size {
            0 => format!("task {index}, {state}"),
            inner => format!("task {index}+{inner:x}, {state}"),
        })
    }

    fn place(&self, at: u64) -> String {
        if let Some(offset) = self.offset(at) {
            return format!("title+{offset:x}");
        }
        if let Some(task) = self.task(at) {
            return task;
        }
        let stack = self
            .frames
            .first()
            .and_then(|frame| within(self.regions, frame.gpr[RSP]))
            .is_some_and(|stack| (stack.start..stack.end).contains(&at));
        match super::owner(self.regions, self.modules, at) {
            (Target::Null, _) => "null".to_owned(),
            (Target::Unmapped, _) => "unmapped".to_owned(),
            (Target::Module, name) if name.is_empty() => "in a mapped file".to_owned(),
            (Target::Module, name) => format!("in {name}"),
            _ if stack => "on the thread's stack".to_owned(),
            _ if SPACE.contains(&(at as usize)) => "title memory".to_owned(),
            _ => "memory outside the title's".to_owned(),
        }
    }

    fn pointer(&self, at: u64) -> String {
        if at >> 47 != 0 {
            let text = at
                .to_le_bytes()
                .iter()
                .all(|byte| (b' '..=b'~').contains(byte));
            let what = if text { "text" } else { "a value" };
            return format!("{what} that is no address");
        }
        let place = self.place(at);
        let holds = match self.memory.u64(at, 0) {
            None => return format!("{at:#x}: {place}"),
            Some(0) => "zeroed".to_owned(),
            Some(first) => match self.offset(first) {
                Some(class) => format!("class title+{class:x}"),
                None if within(self.regions, first).is_some() => "starts with a pointer".to_owned(),
                None => "no class".to_owned(),
            },
        };
        format!("{at:#x}: {place}, {holds}")
    }

    fn streamed(&self, at: u64) -> Option<String> {
        let window = self.memory.u64(self.base + STREAMED, 0)?;
        let size = self.memory.u64(self.base + STREAMED, STREAMED_SIZE)?;
        let on_card = self.memory.u64(self.base + STREAMED, STREAMED_ON_CARD)?;
        let into = [window, on_card]
            .into_iter()
            .find_map(|start| at.checked_sub(start).filter(|&into| into < size))?;
        let mut holds = self.host.holds(window + into);
        holds.retain(|held| held.at <= self.when);
        let ago = |at: Duration| (self.when - at).as_secs_f32();
        let last = holds.first()?;
        if last.given_back {
            return Some(format!("given back {:.2} s ago", ago(last.at)));
        }
        let mut text = format!("{:#x} bytes handed out {:.2} s ago", last.len, ago(last.at));
        if let Some(before) = holds.iter().find(|held| held.given_back) {
            let _ = write!(text, ", given back {:.2} s ago", ago(before.at));
        }
        Some(text)
    }

    fn told(&self, at: u64) -> String {
        let mut text = self.pointer(at);
        if let Some(streamed) = self.streamed(at) {
            text.push_str(", ");
            text.push_str(&streamed);
        }
        text
    }

    fn model(&self, index: u32) -> Option<u64> {
        let index = index & NO_MODEL;
        let used = self.memory.u64(self.base + MODELS_USED, 0)?;
        let used = self.memory.u32(used, u64::from(index / 32) * 4)?;
        (index != NO_MODEL && used >> (index % 32) & 1 != 0).then_some(())?;
        let models = self.memory.u64(self.base + MODELS, 0)?;
        let stride = self.memory.u32(self.base + MODELS_STRIDE, 0)?;
        let model = self
            .memory
            .u64(models, u64::from(index.wrapping_mul(stride)))?;
        self.memory.u64(model, MODEL_KEY)
    }

    fn built(&self) -> Option<String> {
        let at = (0..self.frames.len())
            .find(|&index| self.function(index).is_some_and(|begin| BUILDS.contains(&begin)))?;
        let part = self.frames[at].gpr[RSI];
        let entity = self.memory.u64(part, BUILT)? & !BUILT_TAG;
        let index = self
            .memory
            .u32(self.memory.u64(entity, MODEL)?, MODEL_INDEX)?;
        let mut text = match self.model(index) {
            Some(key) => format!("Building an entity of model {key:#x}"),
            None => format!("Building an entity whose model {index:#x} the title does not know"),
        };
        if self.memory.u64(self.base + PLAYER, 0) == Some(entity) {
            text.push_str(", the player");
        }
        Some(text)
    }

    fn freed(&self) -> Vec<String> {
        let Some(frame) = self
            .frames
            .first()
            .filter(|frame| self.offset(frame.rip) == Some(FREE_REFUSED))
        else {
            return Vec::new();
        };
        let at = frame.gpr[RSI];
        let mut notes = vec![format!("Refused to free {}", self.pointer(at))];
        notes.extend(super::nearby_mapping(self.regions, at, Operation::Read));
        notes
    }

    fn held(&self, reached: Option<u64>) -> Vec<String> {
        let Some(frame) = self
            .frames
            .first()
            .filter(|frame| self.offset(frame.rip).is_some())
        else {
            return Vec::new();
        };
        let registers = || NAMES.iter().zip(frame.gpr).enumerate();
        let through = reached.and_then(|at| {
            let (_, (name, value)) = registers()
                .filter(|(_, (_, value))| at.wrapping_sub(*value) < FIELD_WITHIN)
                .min_by_key(|(_, (_, value))| at.wrapping_sub(*value))?;
            let field = at.wrapping_sub(value);
            Some(format!("Reached {name}+{field:x}, {name} {}", self.told(value)))
        });
        let mut notes: Vec<String> = through.into_iter().collect();
        let mut line = String::new();
        for (index, (name, value)) in registers() {
            let known = SPACE.contains(&(value as usize)) || self.offset(value).is_some();
            if index == RSP || !known {
                continue;
            }
            let part = format!("{name} {}", self.told(value));
            if !line.is_empty() && line.len() + part.len() > NOTE_BYTES {
                notes.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push_str("; ");
            }
            line.push_str(&part);
        }
        notes.extend((!line.is_empty()).then_some(line));
        notes
    }

    fn updated(&self) -> Option<String> {
        let [_, node, above, ..] = self.frames else {
            return None;
        };
        (self.offset(node.rip) == Some(NODE_UPDATED)).then_some(())?;
        let owner = above.gpr[RSI];
        let from = match self.function(2)? {
            NODE_UPDATE => format!("child of {}", self.pointer(owner)),
            TREE_UPDATE => format!(
                "slot {} of its tree",
                self.memory.u32(owner, TREE_SLOT)? as i32
            ),
            _ => return None,
        };
        Some(format!("Updated {}; {from}", self.pointer(node.gpr[RSI])))
    }

    fn map_types(&self) -> Option<String> {
        let rip = self.frames.first()?.rip;
        (self.offset(rip) == Some(MAP_TYPE_REFUSED)).then_some(())?;
        let mut text = "In use:".to_owned();
        for (at, name) in MAP_TYPES {
            let pool = self.memory.u64(self.base + at, 0)?;
            let used = self.memory.u32(pool, POOL_USED)?;
            let size = self.memory.u32(pool, POOL_COUNT)?;
            let _ = write!(text, " {used} of {size} {name},");
        }
        let kept = self.memory.u32(self.base + MAP_FILES_KEPT, 0)?;
        let _ = write!(text, " {kept} map files kept");
        Some(text)
    }

    /// The title writes through a null entry at `AT_POOL_EMPTY` when its atMemoryPool has no free
    /// entry. The list's head counts the entries taken in bits 17 to 33. An entry given back stays
    /// taken until the title frees it: the title notes it in one of two lists, counting as it goes,
    /// and each time it frees, it frees the other list and swaps them. Waiting are the entries noted
    /// since the swap and those of the list not being filled. An entry given back among those of
    /// other pools is not in these lists.
    fn at_pool(&self) -> Option<String> {
        let rip = self.frames.first()?.rip;
        (self.offset(rip) == Some(AT_POOL_EMPTY)).then_some(())?;
        let pool = self.memory.u64(self.base + AT_POOL, 0)?;
        let used = self.memory.u64(pool, AT_POOL_HEAD)? >> 17 & 0x1_ffff;
        let size = self.memory.u32(pool, AT_POOL_COUNT)?;
        let other = u64::from(!self.memory.u32(self.base + AT_POOL_RETURNS_SIDE, 0)? & 1);
        let kept = self.memory.u32(self.base + AT_POOL_RETURNS, other * 4)?;
        let since = self.memory.u32(self.base + AT_POOL_RETURNED, 0)?;
        let waiting = u64::from(kept) + u64::from(since);
        Some(format!(
            "In use: {used} of {size} atMemoryPool entries, {waiting} given back and not yet freed"
        ))
    }

    fn async_jobs(&self) -> Option<String> {
        let rip = self.frames.first()?.rip;
        (self.offset(rip) == Some(ASYNC_JOB_POOL_EXHAUSTED)).then_some(())?;
        let mut text = "In use:".to_owned();
        for (i, (at, name)) in ASYNC_JOB_POOLS.iter().enumerate() {
            let pool = self.memory.u64(self.base + at, 0)?;
            let used = self.memory.u32(pool, POOL_USED)?;
            let size = self.memory.u32(pool, POOL_COUNT)?;
            let sep = if i == 0 { "" } else { "," };
            let _ = write!(text, "{sep} {used} of {size} {name}");
        }
        Some(text)
    }

    /// `eax` says why: `0x1fffe` if no entry was free, `0x1ffff` if the pool has no memory. It is there when the pool can't
    /// be read too.
    fn refused_pool(&self) -> Option<String> {
        let frame = self.frames.first()?;
        let at = self.offset(frame.rip)?;
        let (_, pool, name) = REFUSED_POOLS.iter().find(|(stops, ..)| stops.contains(&at))?;
        let pool = self.memory.u64(self.base + pool, 0);
        let count = |at| self.memory.u32(pool?, at);
        let mut text = match count(POOL_USED).zip(count(POOL_COUNT)) {
            Some((used, size)) => format!("In use: {used} of {size} {name}"),
            None => format!("No count of the {name}"),
        };
        if pool.and_then(|pool| self.memory.u64(pool, 0)) == Some(0) {
            text.push_str(", and the pool has no memory");
        }
        let _ = write!(text, " (eax {:#x})", frame.gpr[RAX] as u32);
        Some(text)
    }

    fn effect(&self) -> Option<String> {
        let frame = self.frames.first()?;
        let at = self.offset(frame.rip)?;
        EFFECT_ASKED.contains(&at).then_some(())?;
        let slot = frame.gpr[RDI];
        let mut text = format!("Effect in slot {slot} of {EFFECT_SLOTS}");
        let kept =
            (slot < EFFECT_SLOTS).then(|| self.memory.u32(frame.gpr[RSI], EFFECT_TYPES + 4 * slot));
        if let Some(kept) = kept.flatten() {
            let _ = write!(text, ", type {kept:#x}");
        }
        let _ = write!(text, ": {}", self.pointer(frame.gpr[RCX]));
        if at == EFFECT_ASKED[1] {
            let _ = write!(
                text,
                "; the function it is asked with: {}",
                self.place(frame.gpr[RAX])
            );
        }
        Some(text)
    }

    fn named(&self, program: u64) -> Option<Option<u32>> {
        let name = self.memory.u32(program, PROGRAM_NAME)?;
        let mark = self.memory.u32(program, PROGRAM_MARK)?;
        Some((mark.rotate_right(12) == name).then_some(name))
    }

    fn script(&self, mod_archives: bool) -> Option<String> {
        let at = (0..self.frames.len()).find(|&index| self.function(index) == Some(INTERPRET))?;
        let frame = &self.frames[at];
        let thread = self.memory.u64(frame.gpr[RSP], INTERPRET_THREAD)?;
        let instance = self.memory.u64(thread, THREAD_INSTANCE)?;
        let program = self.memory.u64(instance, INSTANCE_PROGRAM)?;
        let name = self.named(program)?;
        let Some(name) = name else {
            return Some("In a script of a mod".to_owned());
        };
        let mut text = format!("In script {name:#010x}");
        let first = self.memory.u64(thread, THREAD_FIRST_CALL)?;
        let last = self.memory.u64(thread, THREAD_CALL)?;
        let calls = (0..CALLS)
            .map_while(|depth| last.checked_sub(depth * CALL))
            .take_while(|&call| call >= first);
        for (depth, call) in calls.enumerate() {
            let Some((program, saved)) = self
                .memory
                .u64(call, CALL_PROGRAM)
                .zip(self.memory.u64(call, 0))
            else {
                break;
            };
            let Some((name, code)) = self
                .named(program)
                .zip(self.memory.u64(program, PROGRAM_CODE))
            else {
                break;
            };
            let running = frame.gpr[RSI].wrapping_sub(code);
            let offset = if at == 0 && depth == 0 && running < LONGEST_PROGRAM {
                running
            } else {
                saved.wrapping_sub(code)
            };
            let link = if depth == 0 { "at" } else { "from" };
            let _ = match name {
                Some(name) => write!(text, " {link} {name:#010x}+{offset:x}"),
                None => write!(text, " {link} unnamed+{offset:x}"),
            };
        }
        if mod_archives {
            text.push_str(", with archives of a mod");
        }
        Some(text)
    }
}
