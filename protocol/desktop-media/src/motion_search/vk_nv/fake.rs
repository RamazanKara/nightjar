//! A Vulkan driver that keeps the specification's rules for what `vk_nv` calls, and nothing else:
//! usages, layouts at the time a submission runs, handles in use, the queue's lock, who waits for
//! whom. The engine's searches end when the test says so, and copies do if it asks for that. Every handle a driver would read through
//! carries its fake's number, so that tests run side by side.

use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, c_char, c_void};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use ash::vk::{self, Handle};

use super::{EXTENSION, FLOW, LUMA, Queues};

pub const MAIN_FAMILY: u32 = 0;
pub const FLOW_FAMILY: u32 = 2;

/// What the driver lacks or fails.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Fault {
    #[default]
    None,
    NoExtension,
    NoFeature,
    NoGrid,
    NoFamily,
    NoLuma,
    NoFlowCopies,
    /// The engine's images may be written by shaders, not sampled.
    OnlyStorage,
    /// The call of this name fails.
    At(&'static str),
}

#[derive(Clone)]
enum Command {
    Barriers(Vec<(u64, vk::ImageLayout, vk::ImageLayout)>),
    Copy(u64, vk::ImageLayout, u64, vk::ImageLayout, vk::Extent3D),
    Search { hinted: bool },
}

struct Picture {
    format: vk::Format,
    size: (u32, u32),
    usage: vk::ImageUsageFlags,
    flow: Option<vk::OpticalFlowUsageFlagsNV>,
    families: Vec<u32>,
    layout: vk::ImageLayout,
    bound: bool,
    /// The number of the picture in it; 0 for none.
    holds: u32,
}

/// A search on the engine that has not ended.
struct Running {
    signal: (u64, u64),
    commands: u64,
    images: Vec<u64>,
}

#[derive(Default)]
struct State {
    fault: Fault,
    next: u64,
    pictures: HashMap<u64, Picture>,
    views: HashMap<u64, u64>,
    memory: HashSet<u64>,
    sessions: HashMap<u64, HashMap<i32, u64>>,
    semaphores: HashMap<u64, u64>,
    pools: HashMap<u64, u32>,
    commands: HashMap<u64, (u32, Vec<Command>)>,
    recording: Option<u64>,
    running: Vec<Running>,
    /// Copies take until the test ends them: what each raises then.
    slow_copies: bool,
    copying: Vec<(u64, u64)>,
    /// The newest and the older picture of each search, and whether it took hints.
    searches: Vec<(u32, u32, bool)>,
    locked: bool,
    broken: Vec<String>,
}

impl State {
    fn rule(&mut self, holds: bool, why: impl Into<String>) {
        if !holds {
            self.broken.push(why.into());
        }
    }

    fn handle<T: Handle>(&mut self, of: u64) -> (u64, T) {
        self.next += 1;
        let raw = of << 32 | self.next;
        (raw, T::from_raw(raw))
    }

    fn end_searches(&mut self) {
        for search in std::mem::take(&mut self.running) {
            let (semaphore, value) = search.signal;
            self.semaphores.insert(semaphore, value);
        }
    }

    fn end_copies(&mut self) {
        for (semaphore, value) in std::mem::take(&mut self.copying) {
            self.semaphores.insert(semaphore, value);
        }
    }

    /// Runs what was recorded, as the queue comes to it.
    fn run(&mut self, commands: u64, family: u32) -> (Vec<u64>, bool) {
        let (of, list) = self.commands.get(&commands).cloned().unwrap_or_default();
        self.rule(of == family, "commands of another family's pool");
        self.rule(!list.is_empty(), "nothing was recorded");
        let mut used = Vec::new();
        let mut searched = false;
        for command in list {
            match command {
                Command::Barriers(all) => {
                    for (image, from, to) in all {
                        let Some(picture) = self.pictures.get_mut(&image) else {
                            self.rule(false, "a barrier for no image");
                            continue;
                        };
                        let was = std::mem::replace(&mut picture.layout, to);
                        self.rule(
                            from == vk::ImageLayout::UNDEFINED || from == was,
                            format!(
                                "a barrier from layout {}, the image is in {}",
                                from.as_raw(),
                                was.as_raw()
                            ),
                        );
                        used.push(image);
                    }
                }
                Command::Copy(from, from_layout, to, to_layout, extent) => {
                    let (source, target) = (&self.pictures[&from], &self.pictures[&to]);
                    let right = [
                        (source.layout == from_layout, "copied from another layout"),
                        (target.layout == to_layout, "copied to another layout"),
                        (
                            source.usage.contains(vk::ImageUsageFlags::TRANSFER_SRC),
                            "copied from without the usage",
                        ),
                        (
                            target.usage.contains(vk::ImageUsageFlags::TRANSFER_DST),
                            "copied to without the usage",
                        ),
                        (
                            source.size == target.size
                                && source.size == (extent.width, extent.height),
                            "a copy of another size",
                        ),
                        (
                            (source.format == LUMA) == (target.format == LUMA),
                            "a copy between texels of other sizes",
                        ),
                    ];
                    let holds = source.holds;
                    for (holds, why) in right {
                        self.rule(holds, why);
                    }
                    self.pictures.get_mut(&to).unwrap().holds = holds;
                    used.extend([from, to]);
                }
                Command::Search { hinted } => {
                    self.rule(
                        family == FLOW_FAMILY,
                        "a search outside the engine's family",
                    );
                    searched = true;
                    let bound = self.sessions.values().next().cloned().unwrap_or_default();
                    let at = |point: vk::OpticalFlowSessionBindingPointNV| {
                        bound.get(&point.as_raw()).copied().unwrap_or(0)
                    };
                    let [input, reference, output] = [
                        at(vk::OpticalFlowSessionBindingPointNV::INPUT),
                        at(vk::OpticalFlowSessionBindingPointNV::REFERENCE),
                        at(vk::OpticalFlowSessionBindingPointNV::FLOW_VECTOR),
                    ];
                    self.rule(input != reference, "a picture compared with itself");
                    let mut holds = [0; 3];
                    for (image, holds) in [input, reference, output].iter().zip(&mut holds) {
                        let Some(picture) = self.pictures.get(image) else {
                            self.rule(false, "a search without all its images");
                            continue;
                        };
                        *holds = picture.holds;
                        let general = picture.layout == vk::ImageLayout::GENERAL;
                        self.rule(general, "a search in another layout");
                        used.push(*image);
                    }
                    self.rule(holds[0] != 0 && holds[1] != 0, "a search in nothing");
                    self.searches.push((holds[0], holds[1], hinted));
                    if let Some(picture) = self.pictures.get_mut(&output) {
                        picture.holds = holds[0];
                    }
                }
            }
        }
        (used, searched)
    }
}

static FAKES: Mutex<Vec<(u64, State)>> = Mutex::new(Vec::new());
static ENDED: Condvar = Condvar::new();
static NUMBER: AtomicU64 = AtomicU64::new(1);

fn fakes() -> MutexGuard<'static, Vec<(u64, State)>> {
    FAKES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Runs `work` on the fake `handle` belongs to.
fn on<T>(handle: impl Handle, work: impl FnOnce(u64, &mut State) -> T) -> T {
    let raw = handle.as_raw();
    let number = match raw >> 32 {
        0 => raw,
        number => number,
    };
    let mut all = fakes();
    let state = all
        .iter_mut()
        .find(|(of, _)| *of == number)
        .map(|(_, state)| state)
        .expect("a handle of a fake that is still there");
    work(number, state)
}

/// `made` in `out`, unless the test wants the call to fail.
unsafe fn made<T: Handle>(
    device: vk::Device,
    name: &'static str,
    out: *mut T,
    keep: impl FnOnce(&mut State, u64),
) -> vk::Result {
    on(device, |of, state| {
        if state.fault == Fault::At(name) {
            return vk::Result::ERROR_OUT_OF_DEVICE_MEMORY;
        }
        let (raw, handle) = state.handle::<T>(of);
        keep(state, raw);
        // SAFETY: the caller's output.
        unsafe { out.write(handle) };
        vk::Result::SUCCESS
    })
}

/// The struct of type `T` in the chain behind `next`.
unsafe fn chained<T: vk::TaggedStructure>(next: *const c_void) -> Option<*mut T> {
    let mut next = next.cast::<vk::BaseInStructure>();
    // SAFETY: a chain as the specification has it.
    unsafe {
        while let Some(one) = next.as_ref() {
            if one.s_type == T::STRUCTURE_TYPE {
                return Some(next.cast_mut().cast());
            }
            next = one.p_next;
        }
    }
    None
}

/// The driver for one test.
pub struct Fake(u64);

impl Fake {
    pub fn new(fault: Fault) -> Self {
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let state = State {
            fault,
            ..Default::default()
        };
        fakes().push((number, state));
        Self(number)
    }

    fn with<T>(&self, work: impl FnOnce(&mut State) -> T) -> T {
        on(vk::Device::from_raw(self.0), |_, state| work(state))
    }

    pub fn entry(&self) -> ash::Entry {
        // SAFETY: the fake's own functions.
        unsafe {
            ash::Entry::from_static_fn(ash::StaticFn {
                get_instance_proc_addr,
            })
        }
    }

    pub fn instance(&self) -> ash::Instance {
        // SAFETY: as above.
        unsafe { ash::Instance::load_with(address, vk::Instance::from_raw(self.0)) }
    }

    pub fn physical(&self) -> vk::PhysicalDevice {
        vk::PhysicalDevice::from_raw(self.0)
    }

    pub fn device(&self) -> ash::Device {
        // SAFETY: as above.
        unsafe { ash::Device::load_with(address, vk::Device::from_raw(self.0)) }
    }

    pub fn queues(&self) -> Queues {
        let number = self.0;
        Queues {
            main: vk::Queue::from_raw(number << 32 | u64::from(MAIN_FAMILY)),
            main_family: MAIN_FAMILY,
            flow: vk::Queue::from_raw(number << 32 | u64::from(FLOW_FAMILY)),
            under: Box::new(move |submit| {
                let lock = |locked| {
                    on(vk::Device::from_raw(number), |_, state| {
                        state.locked = locked;
                    });
                };
                lock(true);
                submit();
                lock(false);
            }),
        }
    }

    /// The presenter draws picture `number` into `image`.
    pub fn draw(&self, image: vk::Image, number: u32) {
        self.with(|state| {
            let picture = state.pictures.get_mut(&image.as_raw()).unwrap();
            picture.holds = number;
            let (layout, usage) = (picture.layout, picture.usage);
            state.rule(
                layout == vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                "SDL finds its texture in another layout",
            );
            state.rule(
                usage.contains(vk::ImageUsageFlags::COLOR_ATTACHMENT),
                "drawn to without the usage",
            );
        });
    }

    /// The number of the picture `image` holds the vectors of, as the presenter's shader reads it.
    pub fn read(&self, image: vk::Image) -> u32 {
        self.with(|state| {
            let picture = &state.pictures[&image.as_raw()];
            let (layout, usage, holds) = (picture.layout, picture.usage, picture.holds);
            state.rule(
                layout == vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL
                    && usage.contains(vk::ImageUsageFlags::SAMPLED),
                "SDL cannot sample its texture",
            );
            holds
        })
    }

    pub fn fail(&self, fault: Fault) {
        self.with(|state| state.fault = fault);
    }

    /// The engine ends its searches.
    pub fn end_searches(&self) {
        self.with(State::end_searches);
        ENDED.notify_all();
    }

    /// From here on copies end only with [`Self::end_copies`], as on a card with other work.
    pub fn slow_copies(&self) {
        self.with(|state| state.slow_copies = true);
    }

    pub fn end_copies(&self) {
        self.with(State::end_copies);
        ENDED.notify_all();
    }

    pub fn searches(&self) -> Vec<(u32, u32, bool)> {
        self.with(|state| state.searches.clone())
    }

    pub fn broken(&self) -> Vec<String> {
        self.with(|state| state.broken.clone())
    }

    /// Handles nobody gave back.
    pub fn left_open(&self) -> usize {
        self.with(|state| {
            state.pictures.len()
                + state.views.len()
                + state.memory.len()
                + state.sessions.len()
                + state.semaphores.len()
                + state.pools.len()
        })
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        fakes().retain(|(number, _)| *number != self.0);
    }
}

fn address(name: &CStr) -> *const c_void {
    macro_rules! one_of {
        ($($vk:literal => $function:ident as $kind:ident,)*) => {
            match name.to_bytes() {
                $($vk => { let function: vk::$kind = $function; function as *const c_void })*
                _ => std::ptr::null(),
            }
        };
    }
    one_of! {
        b"vkGetDeviceProcAddr" => get_device_proc_addr as PFN_vkGetDeviceProcAddr,
        b"vkEnumerateDeviceExtensionProperties" => extensions as PFN_vkEnumerateDeviceExtensionProperties,
        b"vkGetPhysicalDeviceFeatures2" => features as PFN_vkGetPhysicalDeviceFeatures2,
        b"vkGetPhysicalDeviceProperties2" => properties as PFN_vkGetPhysicalDeviceProperties2,
        b"vkGetPhysicalDeviceQueueFamilyProperties" => families as PFN_vkGetPhysicalDeviceQueueFamilyProperties,
        b"vkGetPhysicalDeviceImageFormatProperties2" => image_format as PFN_vkGetPhysicalDeviceImageFormatProperties2,
        b"vkGetPhysicalDeviceMemoryProperties" => memory_properties as PFN_vkGetPhysicalDeviceMemoryProperties,
        b"vkGetPhysicalDeviceOpticalFlowImageFormatsNV" => flow_formats as PFN_vkGetPhysicalDeviceOpticalFlowImageFormatsNV,
        b"vkCreateImage" => create_image as PFN_vkCreateImage,
        b"vkDestroyImage" => destroy_image as PFN_vkDestroyImage,
        b"vkGetImageMemoryRequirements" => memory_needs as PFN_vkGetImageMemoryRequirements,
        b"vkAllocateMemory" => allocate_memory as PFN_vkAllocateMemory,
        b"vkFreeMemory" => free_memory as PFN_vkFreeMemory,
        b"vkBindImageMemory" => bind_memory as PFN_vkBindImageMemory,
        b"vkCreateImageView" => create_view as PFN_vkCreateImageView,
        b"vkDestroyImageView" => destroy_view as PFN_vkDestroyImageView,
        b"vkCreateSemaphore" => create_semaphore as PFN_vkCreateSemaphore,
        b"vkDestroySemaphore" => destroy_semaphore as PFN_vkDestroySemaphore,
        b"vkGetSemaphoreCounterValue" => counter as PFN_vkGetSemaphoreCounterValue,
        b"vkWaitSemaphores" => wait as PFN_vkWaitSemaphores,
        b"vkCreateCommandPool" => create_pool as PFN_vkCreateCommandPool,
        b"vkDestroyCommandPool" => destroy_pool as PFN_vkDestroyCommandPool,
        b"vkAllocateCommandBuffers" => allocate_commands as PFN_vkAllocateCommandBuffers,
        b"vkBeginCommandBuffer" => begin as PFN_vkBeginCommandBuffer,
        b"vkEndCommandBuffer" => end as PFN_vkEndCommandBuffer,
        b"vkCmdPipelineBarrier2" => barrier as PFN_vkCmdPipelineBarrier2,
        b"vkCmdCopyImage" => copy_image as PFN_vkCmdCopyImage,
        b"vkQueueSubmit2" => submit as PFN_vkQueueSubmit2,
        b"vkCreateOpticalFlowSessionNV" => create_session as PFN_vkCreateOpticalFlowSessionNV,
        b"vkDestroyOpticalFlowSessionNV" => destroy_session as PFN_vkDestroyOpticalFlowSessionNV,
        b"vkBindOpticalFlowSessionImageNV" => bind_session as PFN_vkBindOpticalFlowSessionImageNV,
        b"vkCmdOpticalFlowExecuteNV" => execute as PFN_vkCmdOpticalFlowExecuteNV,
    }
}

type Allocator<'a> = *const vk::AllocationCallbacks<'a>;

unsafe extern "system" fn get_instance_proc_addr(
    _: vk::Instance,
    name: *const c_char,
) -> vk::PFN_vkVoidFunction {
    // SAFETY: a name from ash; a null address is None.
    unsafe { std::mem::transmute(address(CStr::from_ptr(name))) }
}

unsafe extern "system" fn get_device_proc_addr(
    _: vk::Device,
    name: *const c_char,
) -> vk::PFN_vkVoidFunction {
    // SAFETY: as above.
    unsafe { std::mem::transmute(address(CStr::from_ptr(name))) }
}

/// The usual two calls: how many, then so many.
unsafe fn list<T: Clone>(items: &[T], count: *mut u32, out: *mut T) {
    // SAFETY: the caller's outputs, `count` of them.
    unsafe {
        if !out.is_null() {
            assert!(*count as usize >= items.len());
            for (n, item) in items.iter().enumerate() {
                out.add(n).write(item.clone());
            }
        }
        *count = items.len() as u32;
    }
}

unsafe extern "system" fn extensions(
    card: vk::PhysicalDevice,
    _: *const c_char,
    count: *mut u32,
    out: *mut vk::ExtensionProperties,
) -> vk::Result {
    let mut names = vec![c"VK_KHR_swapchain"];
    if on(card, |_, state| state.fault != Fault::NoExtension) {
        names.push(EXTENSION);
    }
    let names: Vec<_> = names
        .iter()
        .map(|name| {
            vk::ExtensionProperties::default()
                .extension_name(name)
                .unwrap()
        })
        .collect();
    // SAFETY: ash's outputs.
    unsafe { list(&names, count, out) };
    vk::Result::SUCCESS
}

unsafe extern "system" fn features(
    card: vk::PhysicalDevice,
    out: *mut vk::PhysicalDeviceFeatures2<'_>,
) {
    let has = on(card, |_, state| state.fault != Fault::NoFeature);
    // SAFETY: the caller's chain.
    unsafe {
        let flow = chained::<vk::PhysicalDeviceOpticalFlowFeaturesNV>((*out).p_next).unwrap();
        (*flow).optical_flow = has.into();
    }
}

unsafe extern "system" fn properties(
    card: vk::PhysicalDevice,
    out: *mut vk::PhysicalDeviceProperties2<'_>,
) {
    let grid = on(card, |_, state| state.fault != Fault::NoGrid);
    // SAFETY: the caller's chain.
    unsafe {
        let flow = chained::<vk::PhysicalDeviceOpticalFlowPropertiesNV>((*out).p_next).unwrap();
        (*flow).supported_output_grid_sizes = if grid {
            vk::OpticalFlowGridSizeFlagsNV::TYPE_1X1 | vk::OpticalFlowGridSizeFlagsNV::TYPE_4X4
        } else {
            vk::OpticalFlowGridSizeFlagsNV::TYPE_1X1
        };
        ((*flow).min_width, (*flow).min_height) = (32, 32);
        ((*flow).max_width, (*flow).max_height) = (8192, 8192);
    }
}

unsafe extern "system" fn families(
    card: vk::PhysicalDevice,
    count: *mut u32,
    out: *mut vk::QueueFamilyProperties,
) {
    use vk::QueueFlags as Flags;
    let engine = on(card, |_, state| state.fault != Fault::NoFamily);
    let family = |flags| {
        vk::QueueFamilyProperties::default()
            .queue_flags(flags)
            .queue_count(1)
    };
    let mut all = vec![
        family(Flags::GRAPHICS | Flags::COMPUTE | Flags::TRANSFER),
        family(Flags::TRANSFER),
    ];
    if engine {
        all.push(family(Flags::TRANSFER | Flags::OPTICAL_FLOW_NV));
    }
    // SAFETY: ash's outputs.
    unsafe { list(&all, count, out) };
}

/// Whether the driver makes such an image for the engine.
fn makes(
    fault: Fault,
    format: vk::Format,
    usage: vk::ImageUsageFlags,
    flow: vk::OpticalFlowUsageFlagsNV,
) -> bool {
    use vk::ImageUsageFlags as Usage;
    let right = match format {
        LUMA => flow == vk::OpticalFlowUsageFlagsNV::INPUT && fault != Fault::NoLuma,
        FLOW => flow == vk::OpticalFlowUsageFlagsNV::OUTPUT,
        _ => false,
    };
    let copies = fault != Fault::NoFlowCopies || !usage.contains(Usage::TRANSFER_SRC);
    let sampled = fault != Fault::OnlyStorage || !usage.contains(Usage::SAMPLED);
    right && copies && sampled && !usage.contains(Usage::COLOR_ATTACHMENT)
}

unsafe extern "system" fn flow_formats(
    card: vk::PhysicalDevice,
    info: *const vk::OpticalFlowImageFormatInfoNV<'_>,
    count: *mut u32,
    out: *mut vk::OpticalFlowImageFormatPropertiesNV<'_>,
) -> vk::Result {
    let fault = on(card, |_, state| state.fault);
    // SAFETY: the caller's info and outputs.
    unsafe {
        let usage = (*info).usage;
        let formats: Vec<_> = [LUMA, FLOW, vk::Format::B8G8R8A8_UNORM]
            .into_iter()
            .filter(|format| {
                let flags = vk::ImageUsageFlags::empty();
                makes(fault, *format, flags, usage)
                    || *format == vk::Format::B8G8R8A8_UNORM
                        && usage == vk::OpticalFlowUsageFlagsNV::INPUT
            })
            .map(|format| vk::OpticalFlowImageFormatPropertiesNV {
                format,
                ..Default::default()
            })
            .collect();
        list(&formats, count, out.cast());
    }
    vk::Result::SUCCESS
}

unsafe extern "system" fn image_format(
    card: vk::PhysicalDevice,
    info: *const vk::PhysicalDeviceImageFormatInfo2<'_>,
    out: *mut vk::ImageFormatProperties2<'_>,
) -> vk::Result {
    let fault = on(card, |_, state| state.fault);
    // SAFETY: the caller's chain and output.
    unsafe {
        let flow = chained::<vk::OpticalFlowImageFormatInfoNV>((*info).p_next).unwrap();
        if !makes(fault, (*info).format, (*info).usage, (*flow).usage) {
            return vk::Result::ERROR_FORMAT_NOT_SUPPORTED;
        }
        (*out).image_format_properties.max_extent = vk::Extent3D {
            width: 8192,
            height: 8192,
            depth: 1,
        };
    }
    vk::Result::SUCCESS
}

unsafe extern "system" fn memory_properties(
    _: vk::PhysicalDevice,
    out: *mut vk::PhysicalDeviceMemoryProperties,
) {
    // SAFETY: the caller's output.
    unsafe {
        (*out).memory_type_count = 2;
        (*out).memory_types[0].property_flags = vk::MemoryPropertyFlags::HOST_VISIBLE;
        (*out).memory_types[1].property_flags = vk::MemoryPropertyFlags::DEVICE_LOCAL;
    }
}

unsafe extern "system" fn create_image(
    device: vk::Device,
    info: *const vk::ImageCreateInfo<'_>,
    _: Allocator<'_>,
    out: *mut vk::Image,
) -> vk::Result {
    // SAFETY: the caller's info, chain and output.
    unsafe {
        let info = &*info;
        let flow =
            chained::<vk::OpticalFlowImageFormatInfoNV>(info.p_next).map(|flow| (*flow).usage);
        let families = if info.sharing_mode == vk::SharingMode::CONCURRENT {
            std::slice::from_raw_parts(
                info.p_queue_family_indices,
                info.queue_family_index_count as usize,
            )
            .to_vec()
        } else {
            Vec::new()
        };
        made(device, "image", out, |state, raw| {
            let distinct: HashSet<_> = families.iter().collect();
            state.rule(
                info.sharing_mode == vk::SharingMode::EXCLUSIVE
                    || distinct.len() == families.len() && families.len() > 1,
                "a shared image needs two different families",
            );
            if let Some(flow) = flow {
                let fault = state.fault;
                state.rule(
                    makes(fault, info.format, info.usage, flow),
                    "an image the driver does not make",
                );
            }
            state.pictures.insert(
                raw,
                Picture {
                    format: info.format,
                    size: (info.extent.width, info.extent.height),
                    usage: info.usage,
                    flow,
                    families,
                    layout: info.initial_layout,
                    bound: false,
                    holds: 0,
                },
            );
        })
    }
}

unsafe extern "system" fn memory_needs(
    _: vk::Device,
    _: vk::Image,
    out: *mut vk::MemoryRequirements,
) {
    // SAFETY: the caller's output.
    unsafe {
        *out = vk::MemoryRequirements {
            size: 1 << 20,
            alignment: 1 << 16,
            memory_type_bits: 0b10,
        }
    };
}

unsafe extern "system" fn allocate_memory(
    device: vk::Device,
    info: *const vk::MemoryAllocateInfo<'_>,
    _: Allocator<'_>,
    out: *mut vk::DeviceMemory,
) -> vk::Result {
    // SAFETY: the caller's info and output.
    unsafe {
        let kind = (*info).memory_type_index;
        made(device, "memory", out, |state, raw| {
            state.rule(kind == 1, "memory of a kind the image cannot use");
            state.memory.insert(raw);
        })
    }
}

unsafe extern "system" fn bind_memory(
    device: vk::Device,
    image: vk::Image,
    memory: vk::DeviceMemory,
    _: vk::DeviceSize,
) -> vk::Result {
    on(device, |_, state| {
        let known = state.memory.contains(&memory.as_raw());
        state.rule(known, "no such memory");
        let picture = state.pictures.get_mut(&image.as_raw()).unwrap();
        let again = std::mem::replace(&mut picture.bound, true);
        state.rule(!again, "memory bound twice");
        vk::Result::SUCCESS
    })
}

unsafe extern "system" fn create_view(
    device: vk::Device,
    info: *const vk::ImageViewCreateInfo<'_>,
    _: Allocator<'_>,
    out: *mut vk::ImageView,
) -> vk::Result {
    // SAFETY: the caller's info and output.
    unsafe {
        let (image, format) = ((*info).image.as_raw(), (*info).format);
        made(device, "view", out, |state, raw| {
            let picture = &state.pictures[&image];
            // VUID-VkImageViewCreateInfo-image-04441: a copied-only image has no views.
            let viewable = picture.usage.intersects(
                vk::ImageUsageFlags::SAMPLED
                    | vk::ImageUsageFlags::STORAGE
                    | vk::ImageUsageFlags::COLOR_ATTACHMENT,
            );
            let (bound, same) = (picture.bound, picture.format == format);
            state.rule(viewable, "a view of an image without a usage for one");
            state.rule(bound, "a view of an image without memory");
            state.rule(same, "a view in another format");
            state.views.insert(raw, image);
        })
    }
}

unsafe extern "system" fn create_semaphore(
    device: vk::Device,
    info: *const vk::SemaphoreCreateInfo<'_>,
    _: Allocator<'_>,
    out: *mut vk::Semaphore,
) -> vk::Result {
    // SAFETY: the caller's info, chain and output.
    unsafe {
        let counts = chained::<vk::SemaphoreTypeCreateInfo>((*info).p_next)
            .is_some_and(|kind| (*kind).semaphore_type == vk::SemaphoreType::TIMELINE);
        made(device, "semaphore", out, |state, raw| {
            state.rule(counts, "a semaphore that does not count");
            state.semaphores.insert(raw, 0);
        })
    }
}

unsafe extern "system" fn counter(
    device: vk::Device,
    semaphore: vk::Semaphore,
    out: *mut u64,
) -> vk::Result {
    on(device, |_, state| {
        if state.fault == Fault::At("counter") {
            return vk::Result::ERROR_DEVICE_LOST;
        }
        // SAFETY: the caller's output.
        unsafe { *out = state.semaphores[&semaphore.as_raw()] };
        vk::Result::SUCCESS
    })
}

unsafe extern "system" fn wait(
    device: vk::Device,
    info: *const vk::SemaphoreWaitInfo<'_>,
    timeout: u64,
) -> vk::Result {
    // SAFETY: one semaphore and one value.
    let (semaphore, value) = unsafe { ((*(*info).p_semaphores).as_raw(), *(*info).p_values) };
    let end = Instant::now() + Duration::from_nanos(timeout);
    let mut all = fakes();
    loop {
        let state = all
            .iter()
            .find(|(number, _)| *number == device.as_raw())
            .map(|(_, state)| state)
            .expect("the fake outlives what it made");
        if state.semaphores[&semaphore] >= value {
            return vk::Result::SUCCESS;
        }
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return vk::Result::TIMEOUT;
        }
        all = ENDED
            .wait_timeout(all, left)
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .0;
    }
}

unsafe extern "system" fn create_pool(
    device: vk::Device,
    info: *const vk::CommandPoolCreateInfo<'_>,
    _: Allocator<'_>,
    out: *mut vk::CommandPool,
) -> vk::Result {
    // SAFETY: the caller's info and output.
    unsafe {
        let family = (*info).queue_family_index;
        made(device, "pool", out, |state, raw| {
            state.pools.insert(raw, family);
        })
    }
}

unsafe extern "system" fn allocate_commands(
    device: vk::Device,
    info: *const vk::CommandBufferAllocateInfo<'_>,
    out: *mut vk::CommandBuffer,
) -> vk::Result {
    // SAFETY: the caller's info and as many outputs as it asks for.
    unsafe {
        let pool = (*info).command_pool.as_raw();
        for n in 0..(*info).command_buffer_count as usize {
            let result = made(device, "commands", out.add(n), |state, raw| {
                let family = state.pools[&pool];
                state.commands.insert(raw, (family, Vec::new()));
            });
            if result != vk::Result::SUCCESS {
                return result;
            }
        }
    }
    vk::Result::SUCCESS
}

unsafe extern "system" fn begin(
    commands: vk::CommandBuffer,
    _: *const vk::CommandBufferBeginInfo<'_>,
) -> vk::Result {
    on(commands, |_, state| {
        let raw = commands.as_raw();
        let running = state.running.iter().any(|one| one.commands == raw);
        state.rule(!running, "commands recorded while the card runs them");
        state.commands.get_mut(&raw).unwrap().1.clear();
        state.recording = Some(raw);
        vk::Result::SUCCESS
    })
}

unsafe extern "system" fn end(commands: vk::CommandBuffer) -> vk::Result {
    on(commands, |_, state| {
        let was = state.recording.take();
        state.rule(was == Some(commands.as_raw()), "ended without a begin");
        if state.fault == Fault::At("end") {
            vk::Result::ERROR_OUT_OF_HOST_MEMORY
        } else {
            vk::Result::SUCCESS
        }
    })
}

fn add(commands: vk::CommandBuffer, command: Command) {
    on(commands, |_, state| {
        let raw = commands.as_raw();
        let open = state.recording == Some(raw);
        state.rule(open, "a command outside a recording");
        state.commands.get_mut(&raw).unwrap().1.push(command);
    });
}

unsafe extern "system" fn barrier(
    commands: vk::CommandBuffer,
    info: *const vk::DependencyInfo<'_>,
) {
    // SAFETY: the caller's list.
    let barriers = unsafe {
        std::slice::from_raw_parts(
            (*info).p_image_memory_barriers,
            (*info).image_memory_barrier_count as usize,
        )
    };
    let all = barriers
        .iter()
        .map(|one| (one.image.as_raw(), one.old_layout, one.new_layout))
        .collect();
    add(commands, Command::Barriers(all));
}

unsafe extern "system" fn copy_image(
    commands: vk::CommandBuffer,
    from: vk::Image,
    from_layout: vk::ImageLayout,
    to: vk::Image,
    to_layout: vk::ImageLayout,
    count: u32,
    regions: *const vk::ImageCopy,
) {
    assert_eq!(count, 1);
    // SAFETY: one region.
    let extent = unsafe { (*regions).extent };
    add(
        commands,
        Command::Copy(from.as_raw(), from_layout, to.as_raw(), to_layout, extent),
    );
}

unsafe extern "system" fn submit(
    queue: vk::Queue,
    count: u32,
    submits: *const vk::SubmitInfo2<'_>,
    _: vk::Fence,
) -> vk::Result {
    assert_eq!(count, 1);
    // SAFETY: one submission with one command buffer and one semaphore to raise.
    let (commands, wait, signal) = unsafe {
        let submit = &*submits;
        assert_eq!(
            (
                submit.command_buffer_info_count,
                submit.signal_semaphore_info_count
            ),
            (1, 1)
        );
        let wait = (submit.wait_semaphore_info_count > 0).then(|| {
            let wait = &*submit.p_wait_semaphore_infos;
            (wait.semaphore.as_raw(), wait.value)
        });
        let signal = &*submit.p_signal_semaphore_infos;
        (
            (*submit.p_command_buffer_infos).command_buffer.as_raw(),
            wait,
            (signal.semaphore.as_raw(), signal.value),
        )
    };
    let family = queue.as_raw() as u32;
    on(queue, |_, state| {
        let locked = state.locked;
        state.rule(locked, "a submission without the queues' lock");
        if state.fault == Fault::At("submit")
            || state.fault == Fault::At("submit the search") && family == FLOW_FAMILY
        {
            return vk::Result::ERROR_DEVICE_LOST;
        }
        if let Some((semaphore, value)) = wait {
            let there = state.semaphores[&semaphore] >= value;
            state.rule(
                there || family == FLOW_FAMILY,
                "the presenter's queue would stand still for the engine",
            );
        }
        let (value, now) = (signal.1, state.semaphores[&signal.0]);
        state.rule(value > now, "a semaphore that does not rise");
        let (used, searched) = state.run(commands, family);
        let busy = state
            .running
            .iter()
            .any(|one| one.images.iter().any(|image| used.contains(image)));
        state.rule(!busy, "an image used while the engine has it");
        let shared = used.iter().all(|image| {
            let families = &state.pictures[image].families;
            families.contains(&family)
        });
        state.rule(shared, "an image of another family");
        if searched {
            state.running.push(Running {
                signal,
                commands,
                images: used,
            });
        } else if state.slow_copies {
            state.copying.push(signal);
        } else {
            state.semaphores.insert(signal.0, value);
        }
        vk::Result::SUCCESS
    })
}

unsafe extern "system" fn create_session(
    device: vk::Device,
    info: *const vk::OpticalFlowSessionCreateInfoNV<'_>,
    _: Allocator<'_>,
    out: *mut vk::OpticalFlowSessionNV,
) -> vk::Result {
    // SAFETY: the caller's info and output.
    unsafe {
        let info = &*info;
        made(device, "session", out, |state, raw| {
            // VUID-VkOpticalFlowSessionCreateInfoNV 07581 to 07592.
            state.rule(
                (32..=8192).contains(&info.width) && (32..=8192).contains(&info.height),
                "a session outside the limits",
            );
            state.rule(info.image_format == LUMA, "a session for other pictures");
            state.rule(
                info.flow_vector_format == FLOW,
                "a session for other vectors",
            );
            state.rule(
                info.output_grid_size == vk::OpticalFlowGridSizeFlagsNV::TYPE_4X4,
                "a session with another grid, or more than one",
            );
            state.rule(
                info.flags.is_empty() && info.cost_format == vk::Format::UNDEFINED,
                "a session with what was not asked about",
            );
            state.sessions.insert(raw, HashMap::new());
        })
    }
}

unsafe extern "system" fn bind_session(
    device: vk::Device,
    session: vk::OpticalFlowSessionNV,
    point: vk::OpticalFlowSessionBindingPointNV,
    view: vk::ImageView,
    layout: vk::ImageLayout,
) -> vk::Result {
    use vk::OpticalFlowSessionBindingPointNV as Point;
    on(device, |_, state| {
        if state.fault == Fault::At("bind") {
            return vk::Result::ERROR_OUT_OF_HOST_MEMORY;
        }
        let image = state.views[&view.as_raw()];
        let wanted = match point {
            Point::INPUT | Point::REFERENCE => vk::OpticalFlowUsageFlagsNV::INPUT,
            _ => vk::OpticalFlowUsageFlagsNV::OUTPUT,
        };
        let right = state.pictures[&image].flow == Some(wanted);
        let idle = state.running.is_empty();
        state.rule(right, "an image bound for what it was not made for");
        state.rule(
            layout == vk::ImageLayout::GENERAL,
            "bound in another layout",
        );
        state.rule(idle, "bound while the engine runs");
        state
            .sessions
            .get_mut(&session.as_raw())
            .unwrap()
            .insert(point.as_raw(), image);
        vk::Result::SUCCESS
    })
}

unsafe extern "system" fn execute(
    commands: vk::CommandBuffer,
    _: vk::OpticalFlowSessionNV,
    info: *const vk::OpticalFlowExecuteInfoNV<'_>,
) {
    // SAFETY: the caller's info.
    let (flags, regions) = unsafe { ((*info).flags, (*info).region_count) };
    // VUID-VkOpticalFlowExecuteInfoNV-regionCount-07593.
    on(commands, |_, state| {
        state.rule(regions == 0, "regions in a session without them");
    });
    let hinted = !flags.contains(vk::OpticalFlowExecuteFlagsNV::DISABLE_TEMPORAL_HINTS);
    add(commands, Command::Search { hinted });
}

/// The end of a handle; null is allowed, a second time is not.
fn gone(device: vk::Device, raw: u64, take: impl FnOnce(&mut State) -> bool) {
    if raw != 0 {
        on(device, |_, state| {
            let idle = state.running.is_empty();
            state.rule(idle, "freed while the engine runs");
            let there = take(state);
            state.rule(there, "freed twice");
        });
    }
}

unsafe extern "system" fn destroy_image(device: vk::Device, image: vk::Image, _: Allocator<'_>) {
    let raw = image.as_raw();
    gone(device, raw, |state| {
        let viewed = state.views.values().any(|of| *of == raw);
        state.rule(!viewed, "an image freed before its view");
        state.pictures.remove(&raw).is_some()
    });
}

unsafe extern "system" fn free_memory(
    device: vk::Device,
    memory: vk::DeviceMemory,
    _: Allocator<'_>,
) {
    let raw = memory.as_raw();
    gone(device, raw, |state| state.memory.remove(&raw));
}

unsafe extern "system" fn destroy_view(device: vk::Device, view: vk::ImageView, _: Allocator<'_>) {
    let raw = view.as_raw();
    gone(device, raw, |state| state.views.remove(&raw).is_some());
}

unsafe extern "system" fn destroy_semaphore(
    device: vk::Device,
    semaphore: vk::Semaphore,
    _: Allocator<'_>,
) {
    let raw = semaphore.as_raw();
    gone(device, raw, |state| state.semaphores.remove(&raw).is_some());
}

unsafe extern "system" fn destroy_pool(
    device: vk::Device,
    pool: vk::CommandPool,
    _: Allocator<'_>,
) {
    let raw = pool.as_raw();
    gone(device, raw, |state| state.pools.remove(&raw).is_some());
}

unsafe extern "system" fn destroy_session(
    device: vk::Device,
    session: vk::OpticalFlowSessionNV,
    _: Allocator<'_>,
) {
    let raw = session.as_raw();
    gone(device, raw, |state| state.sessions.remove(&raw).is_some());
}
