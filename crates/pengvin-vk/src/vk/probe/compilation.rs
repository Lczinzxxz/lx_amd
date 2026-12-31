use std::ffi::c_void;
use std::sync::OnceLock;

use crate::vk::ffi::*;
use pengvin_probe::{facts::PipelineCreation, raw_ns};

static SHADERS: OnceLock<usize> = OnceLock::new();
static COMPUTE: OnceLock<usize> = OnceLock::new();
static GRAPHICS: OnceLock<usize> = OnceLock::new();

pub(crate) fn hook(name: &str, target: usize) -> usize {
    let (slot, hook) = match name {
        "vkCreateShadersEXT" => (&SHADERS, shaders as PFN_vkCreateShadersEXT as usize),
        "vkCreateComputePipelines" => (&COMPUTE, compute as PFN_vkCreateComputePipelines as usize),
        "vkCreateGraphicsPipelines" => (
            &GRAPHICS,
            graphics as PFN_vkCreateGraphicsPipelines as usize,
        ),
        _ => return target,
    };
    if *slot.get_or_init(|| target) == target {
        hook
    } else {
        target
    }
}

unsafe fn creation(
    operation: u32,
    began: u64,
    ended: u64,
    count: u32,
    result: VkResult,
    out: *const u64,
) -> PipelineCreation {
    // A batch has one elapsed time. Only a successful single creation can own that interval (#337).
    PipelineCreation {
        began,
        ended,
        operation,
        count,
        result,
        driver: if count == 1 && result == VK_SUCCESS {
            unsafe { *out }
        } else {
            0
        },
        flags: 0,
        cache: 0,
        stage: 0,
        code_type: u32::MAX,
        bytes: 0,
    }
}

unsafe extern "system" fn shaders(
    device: VkDevice,
    count: u32,
    infos: *const VkShaderCreateInfoEXT,
    alloc: *const c_void,
    out: *mut VkShaderEXT,
) -> VkResult {
    // SAFETY: hook saved vkCreateShadersEXT with this signature. Input remains valid through return.
    let real: PFN_vkCreateShadersEXT = unsafe { std::mem::transmute(*SHADERS.get().unwrap()) };
    let began = raw_ns();
    let result = unsafe { real(device, count, infos, alloc, out) };
    let ended = raw_ns();
    let _cost = pengvin_probe::tally!("profiler: compilation records");
    let mut call = unsafe { creation(1, began, ended, count, result, out) };
    if result == VK_SUCCESS {
        for index in 0..count {
            // SAFETY: a successful vkCreateShadersEXT initialized every output.
            let handle = unsafe { *out.add(index as usize) };
            if handle != 0 {
                let id = super::shader_created(handle);
                if count == 1 {
                    call.driver = id;
                }
            }
        }
    }
    if count == 1 {
        let info = unsafe { &*infos };
        call.flags = info.flags;
        call.stage = info.stage;
        call.code_type = info.codeType;
        call.bytes = info.codeSize;
    }
    call.emit();
    result
}

unsafe extern "system" fn compute(
    device: VkDevice,
    cache: VkPipelineCache,
    count: u32,
    infos: *const VkComputePipelineCreateInfo,
    alloc: *const c_void,
    out: *mut VkPipeline,
) -> VkResult {
    // SAFETY: hook saved vkCreateComputePipelines with this signature.
    let real: PFN_vkCreateComputePipelines =
        unsafe { std::mem::transmute(*COMPUTE.get().unwrap()) };
    let began = raw_ns();
    let result = unsafe { real(device, cache, count, infos, alloc, out) };
    let ended = raw_ns();
    let _cost = pengvin_probe::tally!("profiler: compilation records");
    let mut call = unsafe { creation(2, began, ended, count, result, out) };
    call.cache = cache;
    if count == 1 {
        call.flags = unsafe { (*infos).flags };
    }
    call.emit();
    result
}

unsafe extern "system" fn graphics(
    device: VkDevice,
    cache: VkPipelineCache,
    count: u32,
    infos: *const ash::vk::GraphicsPipelineCreateInfo<'_>,
    alloc: *const c_void,
    out: *mut VkPipeline,
) -> VkResult {
    // SAFETY: hook saved vkCreateGraphicsPipelines with this signature.
    let real: PFN_vkCreateGraphicsPipelines =
        unsafe { std::mem::transmute(*GRAPHICS.get().unwrap()) };
    let began = raw_ns();
    let result = unsafe { real(device, cache, count, infos, alloc, out) };
    let ended = raw_ns();
    let _cost = pengvin_probe::tally!("profiler: compilation records");
    let mut call = unsafe { creation(3, began, ended, count, result, out) };
    call.cache = cache;
    if count == 1 {
        call.flags = unsafe { (*infos).flags.as_raw() };
    }
    call.emit();
    result
}
