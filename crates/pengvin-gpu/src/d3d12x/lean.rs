//! Programs without the software for formats the arena's texel views do not serve (`Target::arena_lean`).
//!
//! That software stands beside every formatted access and takes about two fifths of a driver's compile time, yet one
//! program of thousands met a buffer that needs it. So it is left out. A program that does meet one gets zeros, and
//! says so in a word of its own (`texel::arena::told`); a thread reads the words, makes that program again with the
//! software, puts it in the first one's place and remembers it for every later start.
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::ptr::null;
use std::sync::{Arc, Mutex, OnceLock, RwLock, Weak};
use std::time::{Duration, Instant};

use pengvin_shader::spirv::texel::arena::{TOLD_WORDS, told_at};
use pengvin_shader::{HwStage, ShaderOptions, spirv::program_id};

use super::backend::{self, Program, Recipe};
use super::objects::{self, StageInput, StageObject};
use crate::vk::{VkContext, VkError, ffi::*};

/// Programs known to need the software, by their word: vertices of three 32-bit floats.
const SHIPPED: &[u32] = &[0x731f];
const LOOK_EVERY: Duration = Duration::from_millis(200);

fn file() -> PathBuf {
    crate::settings::settings().cache.join("shaders").join("full-formats.bin")
}

fn known() -> &'static RwLock<HashSet<u32>> {
    static KNOWN: OnceLock<RwLock<HashSet<u32>>> = OnceLock::new();
    KNOWN.get_or_init(|| {
        let own = std::fs::read(file()).unwrap_or_default();
        let own = own.chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        RwLock::new(SHIPPED.iter().copied().chain(own).collect())
    })
}

/// Whether the program is made without the software. PENGVIN_FULL_FORMATS=1: none is.
pub(super) fn allowed(program: u32) -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    !*OFF.get_or_init(|| std::env::var_os("PENGVIN_FULL_FORMATS").is_some())
        && !known().read().unwrap_or_else(|e| e.into_inner()).contains(&told_at(program))
}

fn remember(words: &[u32]) {
    let mut known = known().write().unwrap_or_else(|e| e.into_inner());
    known.extend(words);
    let mut own: Vec<u32> = known.iter().copied().filter(|word| !SHIPPED.contains(word)).collect();
    own.sort_unstable();
    let bytes: Vec<u8> = own.iter().flat_map(|word| word.to_le_bytes()).collect();
    let path = file();
    let new = path.with_extension("new");
    if let Err(why) = std::fs::write(&new, bytes).and_then(|()| std::fs::rename(&new, &path)) {
        tracing::warn!(%why, "the programs that need every format in software are not kept");
    }
}

/// What is needed to make a stage the title holds once more.
struct Held {
    object: Weak<StageObject>,
    options: ShaderOptions,
    input: StageInput,
    stage: HwStage,
    id: u32,
    full_groups: bool,
    mip_bias: i16,
}

#[derive(Default)]
struct Programs {
    code: Arc<[u8]>,
    held: Vec<Held>,
}

/// By the word the program says it with.
static HELD: Mutex<Option<HashMap<u32, Programs>>> = Mutex::new(None);

/// A stage was made for the title. The first run's preparation holds none.
pub(super) fn made(object: &Arc<StageObject>, recipe: &Recipe<'_>, input: &StageInput) {
    if !recipe.options.target.arena_lean || matches!(recipe.program, Program::Native(_)) || super::compiler::is_full_width() {
        return;
    }
    let runs = if matches!(recipe.program, Program::Title) { recipe.id } else { program_id(recipe.source()) };
    let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
    let programs = held.get_or_insert_with(HashMap::new).entry(told_at(runs)).or_default();
    if programs.held.iter().any(|h| std::ptr::eq(h.object.as_ptr(), Arc::as_ptr(object))) {
        return;
    }
    if programs.held.is_empty() {
        programs.code = recipe.code.as_ref().into();
    } else if *programs.code != *recipe.code {
        // Another program with the same word: it keeps what it has until the next start.
        return;
    }
    programs.held.retain(|h| h.object.strong_count() != 0);
    programs.held.push(Held {
        object: Arc::downgrade(object),
        options: recipe.options.clone(),
        input: *input,
        stage: recipe.stage,
        id: recipe.id,
        full_groups: recipe.full_groups,
        mip_bias: recipe.mip_bias,
    });
}

/// Makes every held stage of the program with the software and puts it in place. Returns how many.
fn make_full(vk: &backend::VkBackend, code: &[u8], held: &[Held]) -> usize {
    let mut done = 0;
    for held in held {
        let Some(object) = held.object.upgrade() else { continue };
        let mut options = held.options.clone();
        options.target.arena_lean = false;
        let mut recipe = Recipe { code: code.into(), options, program: Program::Title, stage: held.stage, id: held.id, full_groups: held.full_groups, mip_bias: held.mip_bias, resolves: None };
        recipe.use_title();
        let input = StageInput { translation: super::pipeline::translation_of(&recipe), ..held.input };
        let made = objects::stage(vk, &input, &|key| vk.stored_object(key), &|sk| vk.stored_object_by_spirv(sk), &|| {
            super::pipeline::spirv_of(&recipe, input.translation)
        });
        match made {
            Ok((full, _)) => {
                object.put_instead(full);
                done += 1;
            }
            Err(why) => tracing::error!(program = format_args!("{:08x}", held.id), %why, "not made with every format"),
        }
    }
    done
}

struct Words(*const u32);
// SAFETY: mapped for the life of the device, only read here.
unsafe impl Send for Words {}

/// Takes what is held of the program and makes it with the software; how many stages.
fn mend(at: u32) -> usize {
    let programs = HELD.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|held| held.remove(&at));
    let Some(programs) = programs else { return 0 };
    remember(&programs.held.iter().map(|held| told_at(held.id)).chain([at]).collect::<Vec<_>>());
    backend::get().map_or(0, |vk| make_full(vk, &programs.code, &programs.held))
}

fn watch(words: Words) {
    let mut said = HashSet::new();
    loop {
        std::thread::sleep(LOOK_EVERY);
        // A stage that was being made while its program was mended.
        for &at in &said {
            mend(at);
        }
        for at in 0..TOLD_WORDS {
            // SAFETY: inside the buffer.
            let word = unsafe { words.0.add(at as usize).read_volatile() };
            if word == 0 || !said.insert(at) {
                continue;
            }
            let began = Instant::now();
            remember(&[at]);
            let made = mend(at);
            tracing::warn!(
                program = format_args!("{at:#06x}"),
                format = word >> 12 & 0x7f,
                selectors = format_args!("{:#05x}", word & 0xfff),
                stages = made,
                took = ?began.elapsed(),
                "a buffer the card's format unit does not serve: the program is made with software for it, from now on"
            );
        }
    }
}

/// The view the programs say it through: a buffer in memory the CPU reads quickly.
pub(super) fn told_view(ctx: &'static VkContext, create: PFN_vkCreateBufferView) -> Result<VkBufferView, VkError> {
    const FLOAT: VkFormat = 100;
    let host = VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT;
    let size = u64::from(TOLD_WORDS) * 4;
    let usage = VK_BUFFER_USAGE_STORAGE_TEXEL_BUFFER_BIT;
    let buffer = ctx
        .create_buffer(size, usage, host | VK_MEMORY_PROPERTY_HOST_CACHED_BIT, false)
        .or_else(|_| ctx.create_buffer(size, usage, host, false))?;
    // SAFETY: mapped and of this size.
    unsafe { buffer.mapped.write_bytes(0, size as usize) };
    let info = VkBufferViewCreateInfo {
        sType: VK_STRUCTURE_TYPE_BUFFER_VIEW_CREATE_INFO,
        pNext: null(),
        flags: 0,
        buffer: buffer.buffer,
        format: FLOAT,
        offset: 0,
        range: size,
    };
    let mut view = VK_NULL_HANDLE;
    // SAFETY: a view of the whole buffer.
    VkError::check("vkCreateBufferView(told)", unsafe { create(ctx.device, &info, null(), &mut view) })?;
    let words = Words(buffer.mapped.cast());
    #[allow(clippy::mem_forget, reason = "read and written until the process ends")]
    std::mem::forget(buffer);
    if let Err(why) = std::thread::Builder::new().name("lean programs".into()).spawn(move || watch(words)) {
        tracing::error!(%why, "no thread reads which programs need every format in software");
    }
    Ok(view)
}
