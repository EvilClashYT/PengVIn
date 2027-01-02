use super::*;
use crate::vk::ffi::{
    VK_FORMAT_R8G8B8A8_UNORM, VK_IMAGE_LAYOUT_UNDEFINED, VK_IMAGE_TILING_OPTIMAL, VK_IMAGE_TYPE_2D,
    VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT, VK_SAMPLE_COUNT_1_BIT, VK_SHARING_MODE_EXCLUSIVE,
    VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO, VK_STRUCTURE_TYPE_IMAGE_MEMORY_REQUIREMENTS_INFO_2,
    VK_STRUCTURE_TYPE_MEMORY_DEDICATED_ALLOCATE_INFO, VK_STRUCTURE_TYPE_MEMORY_DEDICATED_REQUIREMENTS,
    VK_STRUCTURE_TYPE_MEMORY_REQUIREMENTS_2, VkExtent3D, VkImage, VkImageCreateInfo, VkImageMemoryRequirementsInfo2,
    VkMemoryDedicatedAllocateInfo, VkMemoryDedicatedRequirements, VkMemoryRequirements2,
};

pengvin_core::switch!(
    pub(super) TARGETS_ALONE = "dev.gpu.targets_alone", NvidiaAndNvk, Launch,
    "Gives each render target memory of its own: 2 MiB pages on NVIDIA's driver, compression on NVK."
);

pengvin_core::switch!(
    COMPRESSED_DEPTH = "dev.gpu.compressed_depth", NvidiaAndNvk, Launch,
    "Gives depth memory of its own on every card where NVK compresses it, also on those too small to do so for all render targets."
);
pengvin_core::switch!(
    COMPRESSED_ON_12_GB = "dev.gpu.compressed_on_12_gb", NvidiaAndNvk, Launch,
    "Gives render targets memory of their own on 12 GB cards too, where NVK compresses them. Off, only from 14 GiB up."
);
pengvin_core::switch!(
    ASK_COMPRESSION = "dev.gpu.ask_compression", NvidiaAndNvk, Launch,
    "Asks NVK whether it compresses render targets on this kernel driver before they get memory of their own for it on 12 GB cards. Off, goes by the card alone."
);

const TWELVE_GB: std::ops::Range<u64> = 11 << 10..14 << 10;

/// Whether NVK compresses a render target in memory of its own here. The card alone does not tell: NVK leaves compression
/// off where its kernel driver's side of it is missing. It then prefers no dedicated memory for a target either.
fn compresses(ctx: &VkContext) -> bool {
    static ANSWER: OnceLock<bool> = OnceLock::new();
    !ASK_COMPRESSION.on()
        || *ANSWER.get_or_init(|| {
            let Some(compresses) = asked(ctx) else {
                tracing::warn!("render targets: NVK probe image creation failed, keeping the previous allocation policy");
                return true;
            };
            tracing::info!(compresses, "render targets: whether NVK compresses them on this kernel driver");
            compresses
        })
}

/// NVK's answer for a target that is made only to ask and never gets memory, or None when it cannot be made.
fn asked(ctx: &VkContext) -> Option<bool> {
    let info = VkImageCreateInfo {
        sType: VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
        pNext: std::ptr::null(),
        flags: 0,
        imageType: VK_IMAGE_TYPE_2D,
        format: VK_FORMAT_R8G8B8A8_UNORM,
        extent: VkExtent3D { width: 1024, height: 1024, depth: 1 },
        mipLevels: 1,
        arrayLayers: 1,
        samples: VK_SAMPLE_COUNT_1_BIT,
        tiling: VK_IMAGE_TILING_OPTIMAL,
        usage: VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT,
        sharingMode: VK_SHARING_MODE_EXCLUSIVE,
        queueFamilyIndexCount: 0,
        pQueueFamilyIndices: std::ptr::null(),
        initialLayout: VK_IMAGE_LAYOUT_UNDEFINED,
    };
    let mut image = VK_NULL_HANDLE;
    if unsafe { (ctx.dev.create_image)(ctx.device, &info, std::ptr::null(), &mut image) } != VK_SUCCESS {
        return None;
    }
    let compresses = prefers(ctx, image);
    unsafe { (ctx.dev.destroy_image)(ctx.device, image, std::ptr::null()) };
    Some(compresses)
}

fn may_compress_on_12_gb(ctx: &VkContext, local_mib: u64) -> bool {
    TARGETS_ALONE.on() && COMPRESSED_ON_12_GB.on() && ctx.host().compresses_alone() && TWELVE_GB.contains(&local_mib)
}

pub(super) fn compresses_on_12_gb(ctx: &VkContext, local_mib: u64) -> bool {
    may_compress_on_12_gb(ctx, local_mib) && compresses(ctx)
}

/// Whether depth held apart from the title's memory still goes to card-only memory first where the other targets no longer
/// do: it takes the same room either way, and must not start in RAM on a full card.
pub fn keeps_depth_on_card(ctx: &VkContext) -> bool {
    may_compress_on_12_gb(ctx, ctx.local_vram_mib())
}

pub fn compresses_depth(ctx: &VkContext) -> bool {
    TARGETS_ALONE.on() && COMPRESSED_DEPTH.on() && ctx.host().compresses_alone()
}

pub(super) const BLOCK: u64 = u64::MAX - 1;
const LEAST: u64 = 1 << 20;

pub fn allocate_alone(ctx: &'static VkContext, image: VkImage, reqs: &VkMemoryRequirements, what: ImageUse) -> Option<Allocation> {
    if !TARGETS_ALONE.on() || what == ImageUse::Sampled || reqs.size < LEAST {
        return None;
    }
    let kind = card_only_type(ctx, reqs.memoryTypeBits)?;
    let heap = heap(ctx);
    let depth = what == ImageUse::Depth && compresses_depth(ctx);
    if heap.title.is_some() && !depth && !targets_on_card(ctx) || !prefers(ctx, image) || !ctx.device_local_fits(kind, reqs.size) {
        return None;
    }
    let alone = VkMemoryDedicatedAllocateInfo {
        sType: VK_STRUCTURE_TYPE_MEMORY_DEDICATED_ALLOCATE_INFO,
        pNext: std::ptr::null(),
        image,
        buffer: VK_NULL_HANDLE,
    };
    let info = VkMemoryAllocateInfo {
        sType: VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
        pNext: (&raw const alone).cast(),
        allocationSize: reqs.size,
        memoryTypeIndex: kind,
    };
    let mut memory = VK_NULL_HANDLE;
    crate::footprint::site(crate::footprint::Site::ImageBlock);
    if unsafe { (ctx.dev.allocate_memory)(ctx.device, &info, std::ptr::null(), &mut memory) } != VK_SUCCESS {
        return None;
    }
    let allocation = Allocation {
        memory,
        offset: 0,
        size: reqs.size,
        memory_type: kind,
        address: 0,
        window: 0,
        block: BLOCK,
        unknown: Vec::new(),
        zeroed: false,
        aliasable: false,
        used_for: None,
        target_in_ram: false,
    };
    Some(heap.counted(allocation, what))
}

fn prefers(ctx: &VkContext, image: VkImage) -> bool {
    let info = VkImageMemoryRequirementsInfo2 {
        sType: VK_STRUCTURE_TYPE_IMAGE_MEMORY_REQUIREMENTS_INFO_2,
        pNext: std::ptr::null(),
        image,
    };
    let mut alone = VkMemoryDedicatedRequirements {
        sType: VK_STRUCTURE_TYPE_MEMORY_DEDICATED_REQUIREMENTS,
        pNext: std::ptr::null_mut(),
        prefersDedicatedAllocation: 0,
        requiresDedicatedAllocation: 0,
    };
    let mut reqs = VkMemoryRequirements2 {
        sType: VK_STRUCTURE_TYPE_MEMORY_REQUIREMENTS_2,
        pNext: (&raw mut alone).cast(),
        memoryRequirements: VkMemoryRequirements::default(),
    };
    unsafe { (ctx.dev.get_image_memory_requirements2)(ctx.device, &info, &mut reqs) };
    alone.prefersDedicatedAllocation != 0
}

impl Heap {
    pub(super) fn free_alone(&self, allocation: &Allocation) {
        unsafe { (self.ctx.dev.free_memory)(self.ctx.device, allocation.memory, std::ptr::null()) };
    }
}
