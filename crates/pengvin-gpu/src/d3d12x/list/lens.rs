//! What the title shows through a lens (weapon scopes, binoculars), for frame generation.
//!
//! The title draws a lens flat over the finished scene, as a row of whole-screen draws in one list: it blurs what is
//! outside, bends the scene through the glass, blurs the glass's edge, then lays the crosshair, the shading and the ring
//! over it. The scene's depth and motion vectors know nothing of any of it, so a generator given that picture smears it.
//!
//! The scene is therefore copied just before the lens first writes to it, and the draws are remembered with what they
//! read. The generator gets the copy, for which its depth and motion vectors are right. The title's own draws are then
//! issued again over every frame shown, real or generated, with their constants (all of the lens's sway is in them) taken
//! at that frame's time between the last title frame's and this one's.

use super::*;
use crate::d3d12x::backend::PresentPlane;
use crate::d3d12x::descriptors::DescriptorBackend;
use crate::d3d12x::descriptors::native::decode_vsharp_range;
use crate::vk::compose::lens::{self as shown, Lens};
use crate::vk::dlssg::{COLOUR, barrier, blit, image_barrier};
use crate::vk::ffi::{
    VK_PIPELINE_BIND_POINT_GRAPHICS,
    VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, VK_IMAGE_LAYOUT_UNDEFINED,
    VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT, VK_IMAGE_VIEW_TYPE_2D, VkComponentMapping,
};
use crate::vk::image::NativeImageDesc;
use pengvin_linux::title::read_into;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// The pixel program of a lens's first draw: the scene, made small to blur it.
const FIRST: u32 = 0x05ea_98ab;
/// The one that bends the scene through the glass: a row of draws without it is no lens.
const GLASS: u32 = 0x6142_353b;

/// 32-byte descriptors read of each draw's table; none of the programs has more.
const SLOTS: usize = 8;
const MOST_DRAWS: usize = 40;
/// Constant buffers are copied up to this size; past it (tables that never change) the title's own is read.
const MOST_CONSTANTS: u64 = 1536;
const FORMAT: u32 = 24;
const OUTPUTS: std::ops::RangeInclusive<u32> = 27..=29;
const RING: usize = 8 << 20;

type Words = [u32; 8];

struct Draw {
    program: u32,
    binding: Arc<Binding>,
    pushed: [u32; 64],
    /// The table's place in `pushed`.
    table_word: usize,
    table: [Words; SLOTS],
    /// Slot and content.
    constants: Vec<(usize, Vec<u32>)>,
    target: usize,
    viewport: VkViewport,
    scissor: VkRect2D,
    topology: u32,
    cull: (u32, u32),
    blend: [f32; 4],
    count: u32,
}

struct Target {
    va: u64,
    /// Where its descriptors say it is: the title's address only where the title's memory holds the image.
    card: u64,
    attachment: BoundAttachment,
}

struct Row {
    list: VkCommandBuffer,
    frame: u64,
    /// The scene as the title's descriptors name it.
    scene: u64,
    /// The scene as it was before the lens.
    clean: Option<Arc<NativeImage>>,
    draws: Vec<Draw>,
    targets: Vec<Target>,
}

impl Target {
    fn is(&self, address: u64) -> bool {
        address == self.va || address == self.card
    }
}

/// The address in the descriptors of what `color` draws into.
fn card_address(vk: &backend::VkBackend, color: &BoundAttachment) -> u64 {
    let DescriptorBackend::Native(descriptors) = &vk.descriptors else { return color.va };
    color.native
        .and_then(|target| textures::native_at(color.va, target.image))
        .and_then(|(image, _)| descriptors.sampled_image_tsharp(image.default_view))
        .and_then(|words| address(&words))
        .unwrap_or(color.va)
}

impl Row {
    fn size(&self) -> Option<[u32; 2]> {
        let scene = self.targets.iter().find(|t| t.is(self.scene))?;
        Some([scene.attachment.width, scene.attachment.height])
    }

    fn complete(&self) -> bool {
        self.clean.is_some() && self.draws.iter().any(|d| d.program == GLASS)
    }
}

/// The row being recorded; `OPEN` tells every other draw there is one.
static ROW: Mutex<Option<Row>> = Mutex::new(None);
static OPEN: AtomicBool = AtomicBool::new(false);

#[derive(Default)]
struct History {
    /// Rows whose scene went into an image to be presented.
    ready: Vec<(u64, Arc<Row>)>,
    last: Option<(u64, Arc<Row>)>,
}

static HISTORY: Mutex<History> = Mutex::new(History { ready: Vec::new(), last: None });

fn address(words: &Words) -> Option<u64> {
    (words[3] >> 28 >= 8).then(|| (u64::from(words[0]) | u64::from(words[1] & 0xff) << 32) << 8)
}

/// Holds the scenes before the lens: a later frame's may be written while an earlier one waits for its present.
fn clean_image(ctx: &'static VkContext, size: [u32; 2], dxgi: u32) -> Option<Arc<NativeImage>> {
    static IMAGES: Mutex<(usize, Vec<Arc<NativeImage>>)> = Mutex::new((0, Vec::new()));
    const COUNT: usize = 4;
    let mut held = IMAGES.lock().unwrap_or_else(|e| e.into_inner());
    let (turn, images) = &mut *held;
    *turn = (*turn + 1) % COUNT;
    let fits = |i: &Arc<NativeImage>| [i.desc.width, i.desc.height] == size && i.desc.dxgi_format == dxgi;
    if images.get(*turn).is_some_and(fits) {
        return Some(images[*turn].clone());
    }
    let image = NativeImage::create(ctx, NativeImageDesc::tex2d(dxgi, size[0], size[1], 1))
        .inspect_err(|why| tracing::warn!(%why, "a lens's scene is not copied: it is in the scene frame generation reads"))
        .ok()
        .map(Arc::new)?;
    if images.iter().any(|i| !fits(i)) {
        images.clear();
    }
    *turn = images.len().min(COUNT - 1);
    if *turn < images.len() {
        images[*turn] = image.clone();
    } else {
        images.push(image.clone());
    }
    Some(image)
}

impl CommandList {
    /// Before a draw is issued, with everything it needs bound.
    #[inline]
    pub(super) fn lens_draw(&mut self, vk: &backend::VkBackend, pso: &pipeline::PipelineState, call: DrawCall) {
        if self.rtv_count != 1 || self.dsv.is_some() || !self.rendering {
            return;
        }
        let Some(color) = self.rtvs[0] else { return };
        let open = OPEN.load(Ordering::Relaxed);
        if color.dxgi_format == FORMAT {
            self.lens_draw_over(vk, pso, call, color, open);
        } else if open && OUTPUTS.contains(&color.dxgi_format) {
            self.lens_shown(pso, color);
        }
    }

    fn lens_draw_over(&mut self, vk: &backend::VkBackend, pso: &pipeline::PipelineState, call: DrawCall, color: BoundAttachment, open: bool) {
        let Some(binding) = self.graphics_resolved.slots.get(usize::from(self.graphics.resolved)).and_then(|s| s.held.clone()) else { return };
        let pixel = binding.bound.programs()[0];
        let first = pixel == FIRST;
        if !(first || open) || !crate::frame_generation_running() {
            return;
        }
        let DrawCall::Vertices { count, instances: 1, first: 0, first_instance: 0 } = call else { return };
        let Some(target) = color.native else { return };
        if color.mip != 0 || color.first_layer != 0 || color.layer_count > 1 || target.samples != 1 || self.viewport_count != 1 || self.scissor_count != 1 {
            return;
        }
        let Some(topology) = self.topology else { return };
        let Some(table_word) = table_word(pso) else { return };
        let table_at = self.cmd_pushed[table_word] as usize;
        let mut table = [[0u32; 8]; SLOTS];
        if table_at == 0 || read_into(table_at, bytes_mut(table.as_flattened_mut())).is_err() {
            return;
        }

        let mut held = ROW.lock().unwrap_or_else(|e| e.into_inner());
        if first {
            let Some(scene) = address(&table[0]) else { return };
            *held = Some(Row { list: self.cmd, frame: crate::frame::current(), scene, clean: None, draws: Vec::new(), targets: Vec::new() });
            OPEN.store(true, Ordering::Relaxed);
        }
        let Some(row) = held.as_mut().filter(|row| row.list == self.cmd) else { return };
        if row.draws.len() == MOST_DRAWS {
            return;
        }
        let known = row.targets.iter().position(|t| t.va == color.va);
        let card = known.map_or_else(|| card_address(vk, &color), |at| row.targets[at].card);
        if (color.va == row.scene || card == row.scene) && row.clean.is_none() {
            row.clean = clean_image(vk.ctx, [color.width, color.height], color.dxgi_format);
            let Some(clean) = &row.clean else {
                *held = None;
                OPEN.store(false, Ordering::Relaxed);
                return;
            };
            // SAFETY: inside the pass `rendering` says is open; it is opened again as it was, its contents kept.
            unsafe { (vk.ctx.dev.cmd_end_rendering)(self.cmd) };
            let general = (VK_IMAGE_LAYOUT_GENERAL, crate::vk::ffi::VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT, crate::vk::ffi::VK_ACCESS_2_MEMORY_READ_BIT);
            crate::vk::compose::copy_shown(vk.ctx, self.cmd, (target.image, VK_IMAGE_LAYOUT_GENERAL), (clean.image, general), VkExtent2D { width: color.width, height: color.height });
            begin_rendering(vk.ctx, self.cmd, &[Some(color)], None, &[None; 8], None);
        }
        let at = known.unwrap_or_else(|| {
            row.targets.push(Target { va: color.va, card, attachment: color });
            row.targets.len() - 1
        });
        let mut constants = Vec::new();
        for (i, slot) in table.iter().enumerate() {
            if slot[3] >> 28 >= 8 {
                continue;
            }
            if let Some((from, bytes, _)) = decode_vsharp_range([slot[0], slot[1], slot[2], slot[3]])
                && (16..=MOST_CONSTANTS).contains(&bytes)
            {
                let mut words = vec![0u32; bytes as usize / 4];
                if read_into(from as usize, bytes_mut(&mut words)).is_ok() {
                    constants.push((i, words));
                }
            }
        }
        row.draws.push(Draw {
            program: pixel,
            binding,
            pushed: self.cmd_pushed,
            table_word,
            table,
            constants,
            target: at,
            viewport: self.viewports[0],
            scissor: self.scissors[0],
            topology,
            cull: self.graphics.cull,
            blend: self.blend_constants,
            count,
        });
    }

    /// A draw into an image that may be presented: the one that reads the lens's scene ends its row.
    fn lens_shown(&self, pso: &pipeline::PipelineState, color: BoundAttachment) {
        let Some(table_word) = table_word(pso) else { return };
        let table_at = self.cmd_pushed[table_word] as usize;
        let mut slot = [0u32; 8];
        if table_at == 0 || read_into(table_at, bytes_mut(&mut slot)).is_err() {
            return;
        }
        let mut held = ROW.lock().unwrap_or_else(|e| e.into_inner());
        let Some(row) = held.as_ref() else { return };
        let Some(image) = color.native.filter(|_| address(&slot) == Some(row.scene)) else { return };
        let whole = row.size() == Some([color.width, color.height]);
        let fresh = crate::frame::current().saturating_sub(row.frame) <= 1;
        if !whole && fresh {
            return;
        }
        let row = held.take();
        OPEN.store(false, Ordering::Relaxed);
        drop(held);
        if let Some(row) = row.filter(|row| fresh && row.complete()) {
            let mut history = HISTORY.lock().unwrap_or_else(|e| e.into_inner());
            history.ready.retain(|(_, r)| row.frame.saturating_sub(r.frame) <= 3);
            history.ready.push((image.image, Arc::new(row)));
        }
    }
}

/// Where the pixel stage's descriptor table is in the pushed words: the last of its user data in all of these programs.
fn table_word(pso: &pipeline::PipelineState) -> Option<usize> {
    let pixel = pso.users().iter().find(|u| u.kind == pipeline::StageKind::Pixel)?;
    Some(32 + usize::from(pixel.sgprs).clamp(1, 32) - 1)
}

fn bytes_mut(words: &mut [u32]) -> &mut [u8] {
    // SAFETY: any bytes are valid words, and `u8` has no alignment.
    unsafe { std::slice::from_raw_parts_mut(words.as_mut_ptr().cast(), size_of_val(words)) }
}

/// The title's PresentX: the lens in the scene it presents, if any, goes with that image.
pub(in crate::d3d12x) fn present(planes: &[PresentPlane], frame: u64) {
    let mut history = HISTORY.lock().unwrap_or_else(|e| e.into_inner());
    let last = history.last.take();
    for image in planes.iter().filter_map(|p| p.image.as_ref()) {
        let found = history.ready.iter().position(|(shown, row)| *shown == image.image && row.frame <= frame && frame - row.frame <= 1);
        let lens = found.map(|at| {
            let now = history.ready.remove(at).1;
            let before = last.as_ref().filter(|(at, _)| at + 1 == frame).map(|(_, row)| row.clone());
            if before.is_none() {
                tracing::info!(frame, draws = now.draws.len(), "a scope or binoculars are up: drawn over each frame shown");
            }
            history.last = Some((frame, now.clone()));
            Arc::new(Over { now, before }) as Arc<dyn Lens>
        });
        shown::publish(image, frame, lens);
    }
}

/// One title frame's lens and the last one's, if it was up then too.
struct Over {
    now: Arc<Row>,
    before: Option<Arc<Row>>,
}

/// Images of ours in the place of the row's targets. The presenter alone uses them, one frame shown after another.
struct Stage {
    size: [u32; 2],
    of: Vec<(u64, [u32; 2])>,
    images: Vec<Own>,
}

struct Own {
    image: NativeImage,
    view: VkImageView,
    words: Words,
    size: [u32; 2],
}

static STAGE: Mutex<Option<Stage>> = Mutex::new(None);

impl Drop for Own {
    fn drop(&mut self) {
        if let Some(vk) = backend::get() {
            // SAFETY: made with the image, and let go only once the queue is idle.
            unsafe { (vk.ctx.dev.destroy_image_view)(vk.ctx.device, self.view, std::ptr::null()) };
        }
    }
}

impl Own {
    fn new(vk: &'static backend::VkBackend, dxgi: u32, size: [u32; 2]) -> Option<Self> {
        let DescriptorBackend::Native(descriptors) = &vk.descriptors else { return None };
        let mut desc = NativeImageDesc::tex2d(dxgi, size[0], size[1], 1);
        desc.usage |= VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT;
        let image = NativeImage::create(vk.ctx, desc).ok()?;
        let words = descriptors.sampled_image_tsharp(image.default_view)?;
        let view = image.create_custom_view(VK_IMAGE_VIEW_TYPE_2D, image.format_info.vk_format, VkComponentMapping::default(), COLOUR).ok()?;
        Some(Self { image, view, words, size })
    }
}

/// Room below 4 GiB for one frame's tables and constants; far more than the frames in flight can hold.
fn room(bytes: usize) -> Option<usize> {
    static ARENA: UnifiedArena = UnifiedArena::new(false, RING);
    static BASE: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let base = (*BASE.get_or_init(|| ARENA.alloc(RING, 256).filter(|at| at + RING <= 1 << 32)))?;
    let bytes = bytes.next_multiple_of(256);
    let mut at = NEXT.load(Ordering::Relaxed);
    if at + bytes > RING {
        at = 0;
    }
    NEXT.store(at + bytes, Ordering::Relaxed);
    Some(base + at)
}

/// A constant at `t` between the last frame's and this one's; what is no number (counts, flags) is this one's.
fn between(before: u32, now: u32, t: f32) -> u32 {
    let (a, b) = (f32::from_bits(before), f32::from_bits(now));
    let number = |v: f32| v == 0.0 || v.is_normal();
    if before == now || !number(a) || !number(b) { now } else { (a + (b - a) * t).to_bits() }
}

impl Over {
    fn stage<'a>(&self, held: &'a mut Option<Stage>, size: [u32; 2]) -> Option<&'a Stage> {
        let vk = backend::get()?;
        let of: Vec<_> = self.now.targets.iter().map(|t| (t.va, [t.attachment.width, t.attachment.height])).collect();
        let shape = |of: &[(u64, [u32; 2])]| of.iter().map(|(_, size)| *size).collect::<Vec<_>>();
        if held.as_ref().is_none_or(|s| s.size != size || shape(&s.of) != shape(&of)) {
            if held.is_some() {
                let _ = vk.ctx.graphics_queue().wait_idle(vk.ctx);
            }
            *held = None;
            let scene = self.now.size()?;
            let images = self.now.targets.iter().map(|t| {
                let own = [t.attachment.width, t.attachment.height];
                Own::new(vk, t.attachment.dxgi_format, if own == scene { size } else { own })
            });
            let images = images.collect::<Option<Vec<_>>>();
            if images.is_none() {
                warn_once!("a lens cannot be drawn over generated frames: it stays in the scene frame generation reads");
            }
            *held = Some(Stage { size, of, images: images? });
        }
        held.as_ref()
    }
}

impl Lens for Over {
    fn scene(&self, size: [u32; 2]) -> Option<&NativeImage> {
        let [w, h] = self.now.size()?;
        // A picture with bars round it would put the lens in the wrong place.
        if u64::from(w) * u64::from(size[1]) != u64::from(h) * u64::from(size[0]) {
            return None;
        }
        self.stage(&mut STAGE.lock().unwrap_or_else(|e| e.into_inner()), size)?;
        self.now.clean.as_deref()
    }

    fn over(&self, cmd: VkCommandBuffer, source: u64, size: [u32; 2], t: f32) -> Option<VkImageView> {
        let vk = backend::get()?;
        let fns = &vk.fns;
        let mut held = STAGE.lock().unwrap_or_else(|e| e.into_inner());
        let stage = self.stage(&mut held, size)?;
        let row = &*self.now;
        let scene = row.targets.iter().position(|t| t.is(row.scene))?;
        let before = self.before.as_deref().filter(|b| {
            b.draws.len() == row.draws.len() && b.draws.iter().zip(&row.draws).all(|(b, n)| b.program == n.program)
        });

        let fresh: Vec<_> = stage.images.iter().enumerate()
            .map(|(i, own)| image_barrier(own.image.image, COLOUR, VK_IMAGE_LAYOUT_UNDEFINED, if i == scene { VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL } else { VK_IMAGE_LAYOUT_GENERAL }))
            .chain([image_barrier(source, COLOUR, VK_IMAGE_LAYOUT_GENERAL, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL)])
            .collect();
        barrier(vk.ctx, cmd, &fresh);
        let own = &stage.images[scene];
        blit(vk.ctx, cmd, (source, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL), (own.image.image, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL), size);
        barrier(vk.ctx, cmd, &[
            image_barrier(source, COLOUR, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, VK_IMAGE_LAYOUT_GENERAL),
            image_barrier(own.image.image, COLOUR, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, VK_IMAGE_LAYOUT_GENERAL),
        ]);

        vk.descriptors.bind(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, vk.pipeline_layout);
        draw_state::set_fixed_state(fns, cmd);
        let mut state = None;
        let mut bound: Option<BoundId> = None;
        for (i, draw) in row.draws.iter().enumerate() {
            let need = 256 + draw.constants.iter().map(|(_, words)| (4 * words.len()).next_multiple_of(256)).sum::<usize>();
            let base = room(need)?;
            let mut table = draw.table;
            for slot in &mut table {
                if let Some(va) = address(slot)
                    && let Some(at) = row.targets.iter().position(|t| t.is(va))
                {
                    *slot = stage.images[at].words;
                }
            }
            let mut at = base + 256;
            for (k, (slot, words)) in draw.constants.iter().enumerate() {
                let old = before.and_then(|b| b.draws[i].constants.get(k)).filter(|(s, w)| s == slot && w.len() == words.len());
                let to = at as *mut u32;
                for (n, &word) in words.iter().enumerate() {
                    let word = old.map_or(word, |(_, old)| between(old[n], word, t));
                    // SAFETY: inside the room just taken.
                    unsafe { to.add(n).write(word) };
                }
                table[*slot][0] = at as u32;
                table[*slot][1] &= 0xffff_0000;
                at += (4 * words.len()).next_multiple_of(256);
            }
            // SAFETY: as above; 256 bytes hold the table.
            unsafe { (base as *mut [Words; SLOTS]).write(table) };
            let mut pushed = draw.pushed;
            pushed[draw.table_word] = base as u32;

            let target = &row.targets[draw.target];
            let own = &stage.images[draw.target];
            let scale = [own.size[0] as f32 / target.attachment.width as f32, own.size[1] as f32 / target.attachment.height as f32];
            let v = draw.viewport;
            let viewport = VkViewport { x: v.x * scale[0], y: v.y * scale[1], width: v.width * scale[0], height: v.height * scale[1], ..v };
            let whole = draw.scissor.extent.width >= target.attachment.width && draw.scissor.extent.height >= target.attachment.height;
            let scissor = if whole || scale != [1.0; 2] { whole_rect(own.size[0], own.size[1]) } else { draw.scissor };
            let attachment = BoundAttachment { native: None, view: own.view, width: own.size[0], height: own.size[1], twin: None, stencil_twin: None, packed4: None, ..target.attachment };

            draw.binding.bound.bind_diff(vk, cmd, bound.as_ref());
            bound = Some(draw.binding.bound.id());
            push_words(vk, cmd, 0, &pushed);
            begin_rendering(vk.ctx, cmd, &[Some(attachment)], None, &[None; 8], None);
            // SAFETY: a recording command buffer; the state is all a draw of the title's is given, in `apply_dynamic_state`.
            unsafe {
                if let Some(f) = fns.cmd_set_viewport_with_count { f(cmd, 1, &viewport); }
                if let Some(f) = fns.cmd_set_scissor_with_count { f(cmd, 1, &scissor); }
                if let Some(f) = fns.cmd_set_primitive_topology { f(cmd, draw.topology); }
                if let Some(f) = fns.cmd_set_depth_bounds_test_enable { f(cmd, 0); }
                (fns.cmd_set_cull_mode)(cmd, draw.cull.0);
                (fns.cmd_set_front_face)(cmd, draw.cull.1);
                (fns.cmd_set_blend_constants)(cmd, &draw.blend);
                (fns.cmd_set_stencil_reference)(cmd, VK_STENCIL_FACE_FRONT_BIT | VK_STENCIL_FACE_BACK_BIT, 0);
                (fns.cmd_set_depth_bounds)(cmd, 0.0, 1.0);
                (fns.cmd_set_depth_bias)(cmd, 0.0, 0.0, 0.0);
                (fns.cmd_set_primitive_restart_enable)(cmd, 0);
                if let Some(draw_state) = draw.binding.draw.as_deref() { draw_state.apply(fns, cmd, &mut state); }
                (fns.cmd_draw)(cmd, draw.count, 1, 0, 0);
                (vk.ctx.dev.cmd_end_rendering)(cmd);
            }
            barriers::full_barrier(cmd);
        }
        Some(stage.images[scene].image.default_view)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constants_move_with_time_and_counts_do_not() {
        let mid = |a: f32, b: f32| f32::from_bits(between(a.to_bits(), b.to_bits(), 0.25));
        assert_eq!(mid(1.0, 3.0), 1.5);
        assert_eq!(mid(0.0, -4.0), -1.0);
        assert_eq!(between(5, 9, 0.25), 9);
        assert_eq!(between(f32::NAN.to_bits(), 1.0f32.to_bits(), 0.25), 1.0f32.to_bits());
    }
}
