use std::ffi::c_void;
use std::sync::OnceLock;

use crate::vk::ffi::*;

static ACQUIRE: OnceLock<usize> = OnceLock::new();
static CREATE: OnceLock<usize> = OnceLock::new();
static DESTROY: OnceLock<usize> = OnceLock::new();
static SIGNAL: [OnceLock<usize>; 2] = [const { OnceLock::new() }; 2];

pub(crate) fn semaphore(name: &str, target: usize) -> usize {
    let (slot, hook) = match name {
        "vkAcquireNextImageKHR" => (&ACQUIRE, acquire as *const ()),
        "vkCreateSemaphore" => (&CREATE, create as *const ()),
        "vkDestroySemaphore" => (&DESTROY, destroy as *const ()),
        "vkSignalSemaphore" => (&SIGNAL[0], signal::<0> as *const ()),
        "vkSignalSemaphoreKHR" => (&SIGNAL[1], signal::<1> as *const ()),
        _ => return target,
    };
    // A later vkGetDeviceProcAddr for another device must leave earlier thunks calling their original driver.
    if *slot.get_or_init(|| target) == target { hook as usize } else { target }
}

unsafe extern "system" fn acquire(
    device: VkDevice, swapchain: VkSwapchainKHR, timeout: u64, semaphore: VkSemaphore, fence: VkFence, index: *mut u32,
) -> VkResult {
    // SAFETY: semaphore installs this thunk only for vkAcquireNextImageKHR with its original ABI.
    let real: PFN_vkAcquireNextImageKHR = unsafe { std::mem::transmute(*ACQUIRE.get().unwrap()) };
    let result = unsafe { real(device, swapchain, timeout, semaphore, fence, index) };
    if semaphore != VK_NULL_HANDLE && matches!(result, VK_SUCCESS | VK_SUBOPTIMAL_KHR) {
        // SAFETY: vkAcquireNextImageKHR writes the image index on both accepted results.
        let image = unsafe { *index };
        pengvin_probe::emit!(SwapchainAcquire { semaphore, swapchain, image, suboptimal: result == VK_SUBOPTIMAL_KHR });
    }
    result
}

unsafe extern "system" fn create(
    device: VkDevice, info: *const VkSemaphoreCreateInfo, allocator: *const c_void, out: *mut VkSemaphore,
) -> VkResult {
    // SAFETY: semaphore installs this thunk only for vkCreateSemaphore, after saving its address.
    let real: PFN_vkCreateSemaphore = unsafe { std::mem::transmute(*CREATE.get().unwrap()) };
    let result = unsafe { real(device, info, allocator, out) };
    if result == VK_SUCCESS {
        // SAFETY: vkCreateSemaphore initialized the output and the caller's pNext chain is still live.
        let (semaphore, mut next) = unsafe { (*out, (*info).pNext.cast::<ash::vk::BaseInStructure>()) };
        let mut initial = None;
        while let Some(header) = unsafe { next.as_ref() } {
            if header.s_type == ash::vk::StructureType::SEMAPHORE_TYPE_CREATE_INFO {
                // SAFETY: sType identifies this member of the Vulkan input chain.
                let ty = unsafe { &*next.cast::<VkSemaphoreTypeCreateInfo>() };
                if ty.semaphoreType == VK_SEMAPHORE_TYPE_TIMELINE {
                    initial = Some(ty.initialValue);
                }
                break;
            }
            next = header.p_next;
        }
        pengvin_probe::emit!(SemaphoreEvent { semaphore, operation: if initial.is_some() { 2 } else { 1 }, value: initial.unwrap_or(0) });
    }
    result
}

unsafe extern "system" fn destroy(device: VkDevice, semaphore: VkSemaphore, allocator: *const c_void) {
    // The driver can reuse this handle on another thread as soon as vkDestroySemaphore frees it (#337).
    if semaphore != VK_NULL_HANDLE {
        pengvin_probe::emit!(SemaphoreEvent { semaphore, operation: 3, value: 0 });
    }
    // SAFETY: semaphore saved the original vkDestroySemaphore before returning this thunk.
    let real: PFN_vkDestroySemaphore = unsafe { std::mem::transmute(*DESTROY.get().unwrap()) };
    unsafe { real(device, semaphore, allocator) };
}

unsafe extern "system" fn signal<const SLOT: usize>(device: VkDevice, info: *const VkSemaphoreSignalInfo) -> VkResult {
    // SAFETY: vkSignalSemaphore and its KHR alias have identical signatures and separate saved addresses.
    let real: PFN_vkSignalSemaphore = unsafe { std::mem::transmute(*SIGNAL[SLOT].get().unwrap()) };
    let result = unsafe { real(device, info) };
    if result == VK_SUCCESS {
        // SAFETY: the caller keeps the signal info live until vkSignalSemaphore returns.
        let info = unsafe { &*info };
        pengvin_probe::emit!(SemaphoreEvent { semaphore: info.semaphore, operation: 4, value: info.value });
    }
    result
}
