use super::ffi;

// A zero count permits a null pointer in VkDependencyInfo. For nonempty arrays
// vkCmdPipelineBarrier2 keeps all three kinds readable until the thunk returns.
pub(super) unsafe fn dependency(info: &ffi::VkDependencyInfo, commands: &mut super::Commands) -> u64 {
    let mut scope = pengvin_probe::facts::BarrierScope {
        list: 0, index: commands.details.len() as u32, src_stage: 0, dst_stage: 0,
        src_access: 0, dst_access: 0, transitions: 0, families: 0,
    };
    macro_rules! collect {
        ($count:expr, $ptr:expr, $barrier:ident, $change:expr, $family:expr) => {
            if $count != 0 {
                for $barrier in unsafe { std::slice::from_raw_parts($ptr, $count as usize) } {
                    scope.src_stage |= $barrier.srcStageMask;
                    scope.dst_stage |= $barrier.dstStageMask;
                    scope.src_access |= $barrier.srcAccessMask;
                    scope.dst_access |= $barrier.dstAccessMask;
                    scope.transitions += u32::from($change);
                    scope.families += u32::from($family);
                }
            }
        };
    }
    collect!(info.memoryBarrierCount, info.pMemoryBarriers, b, false, false);
    collect!(info.bufferMemoryBarrierCount, info.pBufferMemoryBarriers, b, false, b.srcQueueFamilyIndex != b.dstQueueFamilyIndex);
    collect!(info.imageMemoryBarrierCount, info.pImageMemoryBarriers, b, b.oldLayout != b.newLayout, b.srcQueueFamilyIndex != b.dstQueueFamilyIndex);
    commands.barriers.push(scope);
    pengvin_probe::layout::barrier::pack(scope.src_stage, scope.dst_stage, info.memoryBarrierCount,
        info.bufferMemoryBarrierCount, info.imageMemoryBarrierCount, scope.transitions != 0)
}
