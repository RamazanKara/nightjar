//! Motion search with `VK_NV_optical_flow` on the Linux presenter's Vulkan device, from the
//! extension's specification.
//!
//! The presenter's own textures stay plain ones: it writes a picture's luma into [`Flow::luma`]
//! and reads the driver's vectors from [`Flow::found`], both always in SHADER_READ_ONLY_OPTIMAL
//! between its uses, as SDL wants the images it wraps. What the engine reads and writes are images
//! of this module, filled and emptied by copies on the presenter's queue. The engine's queue waits
//! for the copy there; the presenter's queue never waits for the engine, it is only looked at
//! ([`Flow::vectors`]).
//!
//! The device has to be made with [`EXTENSION`], its feature `opticalFlow`, `synchronization2` and
//! `timelineSemaphore`, and with a queue of the family [`Offer::family`].
//!
//! `stream::frame_gen::engine` is what the renderer does with it.
//!
//! Tested against `fake`, which keeps the specification's rules. It has not run on a real card.

use std::sync::mpsc::{Sender, channel};
use std::thread::JoinHandle;
use std::time::Duration;

use ash::vk;
use nightjar_core::frame_gen::Search;

use super::{Fed, Reduce, Turn};

pub const EXTENSION: &std::ffi::CStr = ash::nv::optical_flow::NAME;
/// The edge of the driver's blocks: the one every generation has.
const GRID: u32 = 4;
/// From the newest picture to the older one, 5 bits of fraction: the contract's, backwards.
const SCALE: f32 = -1.0 / 32.0;
const LUMA: vk::Format = vk::Format::R8_UNORM;
const FLOW: vk::Format = vk::Format::R16G16_S10_5_NV;
/// The same bits for a shader.
const FOUND: vk::Format = vk::Format::R16G16_SINT;
/// How long the end waits for the card before it leaves everything as it is. It may be the
/// presenting thread that waits, for an engine that hangs.
const LAST_WAIT: Duration = Duration::from_millis(100);

/// Runs a submission under the lock of the device's queues.
pub type Under = Box<dyn Fn(&mut dyn FnMut()) + Send>;
pub type Waker = std::sync::Arc<dyn Fn() + Send + Sync>;

fn failed(what: &'static str) -> impl Fn(vk::Result) -> String {
    move |error| format!("{what}: {error}")
}

/// What a card offers for one picture size.
#[derive(Clone, Copy)]
pub struct Offer {
    /// The queue family of the engine.
    pub family: u32,
    /// What its images can be made for besides the engine: a view needs one of these.
    luma_usage: vk::ImageUsageFlags,
    flow_usage: vk::ImageUsageFlags,
}

/// The queue family of `physical`'s optical flow engine, or why it has none.
///
/// # Safety
/// `instance` is live, of Vulkan 1.1 or later, and `physical` one of its cards.
pub unsafe fn engine(
    instance: &ash::Instance,
    physical: vk::PhysicalDevice,
) -> Result<u32, String> {
    // SAFETY: the caller's contract; the outputs are this function's own.
    unsafe {
        let listed = instance
            .enumerate_device_extension_properties(physical)
            .map_err(failed("the card's extensions"))?;
        if !listed
            .iter()
            .any(|one| one.extension_name_as_c_str() == Ok(EXTENSION))
        {
            return Err("the driver has no VK_NV_optical_flow".into());
        }
        let mut flow = vk::PhysicalDeviceOpticalFlowFeaturesNV::default();
        let mut features = vk::PhysicalDeviceFeatures2::default().push_next(&mut flow);
        instance.get_physical_device_features2(physical, &mut features);
        if flow.optical_flow != vk::TRUE {
            return Err("the card has no optical flow engine".into());
        }
        instance
            .get_physical_device_queue_family_properties(physical)
            .iter()
            .position(|family| {
                family.queue_count > 0
                    && family.queue_flags.contains(vk::QueueFlags::OPTICAL_FLOW_NV)
            })
            .map(|family| family as u32)
            .ok_or("no queue for optical flow".into())
    }
}

/// Asks `physical` for optical flow at `size`, or says why there is none.
///
/// # Safety
/// As [`engine`]; `entry` made the instance.
pub unsafe fn ask(
    entry: &ash::Entry,
    instance: &ash::Instance,
    physical: vk::PhysicalDevice,
    size: (u32, u32),
) -> Result<Offer, String> {
    // SAFETY: the caller's contract; the outputs are this function's own.
    unsafe {
        let family = engine(instance, physical)?;
        let mut limits = vk::PhysicalDeviceOpticalFlowPropertiesNV::default();
        let mut properties = vk::PhysicalDeviceProperties2::default().push_next(&mut limits);
        instance.get_physical_device_properties2(physical, &mut properties);
        if !limits
            .supported_output_grid_sizes
            .contains(vk::OpticalFlowGridSizeFlagsNV::TYPE_4X4)
        {
            return Err(format!("no vectors for {GRID}x{GRID} pixels"));
        }
        if !(limits.min_width..=limits.max_width).contains(&size.0)
            || !(limits.min_height..=limits.max_height).contains(&size.1)
        {
            return Err(format!(
                "{}x{} is outside the driver's {}x{} to {}x{}",
                size.0,
                size.1,
                limits.min_width,
                limits.min_height,
                limits.max_width,
                limits.max_height
            ));
        }
        let asks = ash::nv::optical_flow::Instance::new(entry, instance);
        let usage = |format, flow, transfer, what: &str| {
            usage(&asks, instance, physical, size, format, flow, transfer)
                .and_then(|found| found.ok_or_else(|| format!("the driver takes no {what}")))
        };
        Ok(Offer {
            family,
            luma_usage: usage(
                LUMA,
                vk::OpticalFlowUsageFlagsNV::INPUT,
                vk::ImageUsageFlags::TRANSFER_DST,
                "8-bit luma pictures",
            )?,
            flow_usage: usage(
                FLOW,
                vk::OpticalFlowUsageFlagsNV::OUTPUT,
                vk::ImageUsageFlags::TRANSFER_SRC,
                "16-bit vectors that can be copied",
            )?,
        })
    }
}

/// The usage an image of `format` for the engine's `flow` can be made with: `transfer`, and one an
/// image view may have.
unsafe fn usage(
    asks: &ash::nv::optical_flow::Instance,
    instance: &ash::Instance,
    physical: vk::PhysicalDevice,
    size: (u32, u32),
    format: vk::Format,
    flow: vk::OpticalFlowUsageFlagsNV,
    transfer: vk::ImageUsageFlags,
) -> Result<Option<vk::ImageUsageFlags>, String> {
    let info = vk::OpticalFlowImageFormatInfoNV::default().usage(flow);
    let list = asks.fp().get_physical_device_optical_flow_image_formats_nv;
    let mut count = 0;
    // SAFETY: the caller's card; the second call fills as many as the first counted.
    let formats = unsafe {
        list(physical, &info, &mut count, std::ptr::null_mut())
            .result()
            .map_err(failed("the engine's formats"))?;
        let mut formats = vec![vk::OpticalFlowImageFormatPropertiesNV::default(); count as usize];
        list(physical, &info, &mut count, formats.as_mut_ptr())
            .result()
            .map_err(failed("the engine's formats"))?;
        formats.truncate(count as usize);
        formats
    };
    if !formats.iter().any(|one| one.format == format) {
        return Ok(None);
    }
    for view in [vk::ImageUsageFlags::SAMPLED, vk::ImageUsageFlags::STORAGE] {
        let mut flow = vk::OpticalFlowImageFormatInfoNV::default().usage(flow);
        let asked = vk::PhysicalDeviceImageFormatInfo2::default()
            .format(format)
            .ty(vk::ImageType::TYPE_2D)
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(transfer | view)
            .push_next(&mut flow);
        let mut found = vk::ImageFormatProperties2::default();
        // SAFETY: the caller's card and an owned output.
        let answer = unsafe {
            instance.get_physical_device_image_format_properties2(physical, &asked, &mut found)
        };
        match answer {
            Ok(()) => {
                let most = found.image_format_properties.max_extent;
                if most.width >= size.0 && most.height >= size.1 {
                    return Ok(Some(transfer | view));
                }
            }
            Err(vk::Result::ERROR_FORMAT_NOT_SUPPORTED) => {}
            Err(error) => return Err(failed("the engine's images")(error)),
        }
    }
    Ok(None)
}

/// The device's queues this uses.
pub struct Queues {
    /// The presenter's, where the caller's own work with [`Flow::luma`] goes too.
    pub main: vk::Queue,
    pub main_family: u32,
    /// One of the family [`Offer::family`], this module's alone.
    pub flow: vk::Queue,
    /// Held around every submission, as SDL holds it while it waits for the whole device.
    pub under: Under,
}

#[derive(Clone, Copy, Default)]
struct Image {
    image: vk::Image,
    memory: vk::DeviceMemory,
    view: vk::ImageView,
}

/// A counter on the card, and the value of the last work that raises it.
#[derive(Clone, Copy, Default)]
struct End {
    semaphore: vk::Semaphore,
    last: u64,
}

impl End {
    fn info(&self, stage: vk::PipelineStageFlags2) -> vk::SemaphoreSubmitInfo<'static> {
        vk::SemaphoreSubmitInfo::default()
            .semaphore(self.semaphore)
            .value(self.last)
            .stage_mask(stage)
    }
}

/// Tells the thread that waits for the searches' ends of the next one.
struct Wakes {
    tell: Option<Sender<u64>>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Wakes {
    fn drop(&mut self) {
        self.tell = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Optical flow for pictures of one size.
pub struct Flow {
    device: ash::Device,
    calls: ash::nv::optical_flow::Device,
    session: vk::OpticalFlowSessionNV,
    queues: Queues,
    size: (u32, u32),
    luma: Image,
    found: Image,
    inputs: [Image; 2],
    output: Image,
    pools: [vk::CommandPool; 2],
    copy_in: vk::CommandBuffer,
    copy_out: vk::CommandBuffer,
    search: vk::CommandBuffer,
    /// The presenter's queue's work of this module, and the engine's.
    copied: End,
    searched: End,
    turn: Turn,
    /// A search was begun and its vectors were not handed over yet.
    waiting: bool,
    wakes: Option<Wakes>,
}

impl Flow {
    /// For pictures of `size` on a device made as the module's text says.
    ///
    /// # Safety
    /// `device` is of `physical`, was made with what [`ask`] offered for this size, and outlives
    /// this. The queues are its own.
    pub unsafe fn new(
        instance: &ash::Instance,
        physical: vk::PhysicalDevice,
        device: &ash::Device,
        offer: Offer,
        queues: Queues,
        size: (u32, u32),
    ) -> Result<Self, String> {
        // From here on dropping it frees what was made: nothing is a valid handle to destroy.
        let mut made = Self {
            calls: ash::nv::optical_flow::Device::new(instance, device),
            device: device.clone(),
            session: vk::OpticalFlowSessionNV::null(),
            queues,
            size,
            luma: Image::default(),
            found: Image::default(),
            inputs: Default::default(),
            output: Image::default(),
            pools: Default::default(),
            copy_in: vk::CommandBuffer::null(),
            copy_out: vk::CommandBuffer::null(),
            search: vk::CommandBuffer::null(),
            copied: End::default(),
            searched: End::default(),
            turn: Turn::default(),
            waiting: false,
            wakes: None,
        };
        // SAFETY: the caller's contract.
        unsafe {
            let memory = instance.get_physical_device_memory_properties(physical);
            made.make_images(&memory, offer)?;
            made.make_session()?;
            made.make_commands(offer.family)?;
            made.ready_images()?;
        }
        Ok(made)
    }

    fn found_size(&self) -> (u32, u32) {
        (self.size.0.div_ceil(GRID), self.size.1.div_ceil(GRID))
    }

    unsafe fn make_images(
        &mut self,
        memory: &vk::PhysicalDeviceMemoryProperties,
        offer: Offer,
    ) -> Result<(), String> {
        use vk::{ImageUsageFlags as Usage, OpticalFlowUsageFlagsNV as ForFlow};
        let (size, grid) = (self.size, self.found_size());
        let plain = Usage::SAMPLED | Usage::TRANSFER_SRC | Usage::TRANSFER_DST;
        let families = [self.queues.main_family, offer.family];
        let device = self.device.clone();
        // Each is filled in place, so that one half made is freed too.
        for (image, size, format, usage, flow) in [
            (
                &mut self.luma,
                size,
                LUMA,
                plain | Usage::COLOR_ATTACHMENT,
                None,
            ),
            (&mut self.found, grid, FOUND, plain, None),
            (
                &mut self.output,
                grid,
                FLOW,
                offer.flow_usage,
                Some(ForFlow::OUTPUT),
            ),
        ]
        .into_iter()
        .chain(
            self.inputs
                .iter_mut()
                .map(|input| (input, size, LUMA, offer.luma_usage, Some(ForFlow::INPUT))),
        ) {
            // SAFETY: the caller's device.
            unsafe { image.make(&device, memory, size, format, usage, flow, &families)? };
        }
        Ok(())
    }

    unsafe fn make_session(&mut self) -> Result<(), String> {
        let info = vk::OpticalFlowSessionCreateInfoNV::default()
            .width(self.size.0)
            .height(self.size.1)
            .image_format(LUMA)
            .flow_vector_format(FLOW)
            .output_grid_size(vk::OpticalFlowGridSizeFlagsNV::TYPE_4X4)
            .performance_level(vk::OpticalFlowPerformanceLevelNV::FAST);
        // SAFETY: the caller's device and an owned output.
        unsafe {
            (self.calls.fp().create_optical_flow_session_nv)(
                self.device.handle(),
                &info,
                std::ptr::null(),
                &mut self.session,
            )
        }
        .result()
        .map_err(failed("opening optical flow"))?;
        // SAFETY: images made for this.
        unsafe {
            self.bind(
                vk::OpticalFlowSessionBindingPointNV::FLOW_VECTOR,
                self.output,
            )
        }
    }

    /// # Safety
    /// The engine is idle, and `image` was made for `point`.
    unsafe fn bind(
        &self,
        point: vk::OpticalFlowSessionBindingPointNV,
        image: Image,
    ) -> Result<(), String> {
        // SAFETY: the caller's contract.
        unsafe {
            (self.calls.fp().bind_optical_flow_session_image_nv)(
                self.device.handle(),
                self.session,
                point,
                image.view,
                vk::ImageLayout::GENERAL,
            )
        }
        .result()
        .map_err(failed("giving optical flow its pictures"))
    }

    unsafe fn make_commands(&mut self, flow_family: u32) -> Result<(), String> {
        let what = "optical flow's commands";
        // SAFETY: the caller's device.
        unsafe {
            for (pool, family) in self
                .pools
                .iter_mut()
                .zip([self.queues.main_family, flow_family])
            {
                *pool = self
                    .device
                    .create_command_pool(
                        &vk::CommandPoolCreateInfo::default()
                            .queue_family_index(family)
                            .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER),
                        None,
                    )
                    .map_err(failed(what))?;
            }
            let take = |pool, count| {
                self.device
                    .allocate_command_buffers(
                        &vk::CommandBufferAllocateInfo::default()
                            .command_pool(pool)
                            .level(vk::CommandBufferLevel::PRIMARY)
                            .command_buffer_count(count),
                    )
                    .map_err(failed(what))
            };
            let copies = take(self.pools[0], 2)?;
            (self.copy_in, self.copy_out) = (copies[0], copies[1]);
            self.search = take(self.pools[1], 1)?[0];
            for end in [&mut self.copied, &mut self.searched] {
                let mut counts = vk::SemaphoreTypeCreateInfo::default()
                    .semaphore_type(vk::SemaphoreType::TIMELINE);
                end.semaphore = self
                    .device
                    .create_semaphore(
                        &vk::SemaphoreCreateInfo::default().push_next(&mut counts),
                        None,
                    )
                    .map_err(failed("optical flow's semaphores"))?;
            }
        }
        Ok(())
    }

    /// Brings the images into the layouts they rest in.
    unsafe fn ready_images(&mut self) -> Result<(), String> {
        let (from, all) = (
            vk::ImageLayout::UNDEFINED,
            vk::PipelineStageFlags2::ALL_COMMANDS,
        );
        let barriers = [
            (self.luma, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL),
            (self.found, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL),
            (self.output, vk::ImageLayout::GENERAL),
            (self.inputs[0], vk::ImageLayout::GENERAL),
            (self.inputs[1], vk::ImageLayout::GENERAL),
        ]
        .map(|(image, to)| {
            image.barrier(
                (from, vk::PipelineStageFlags2::NONE, vk::AccessFlags2::NONE),
                (to, all, vk::AccessFlags2::MEMORY_READ),
            )
        });
        // SAFETY: new images on the caller's device, before any other use.
        unsafe {
            self.record(self.copy_in, |device, commands| {
                device.cmd_pipeline_barrier2(
                    commands,
                    &vk::DependencyInfo::default().image_memory_barriers(&barriers),
                );
            })?;
            self.submit_copy(self.copy_in, None)
        }
    }

    unsafe fn record(
        &self,
        commands: vk::CommandBuffer,
        work: impl FnOnce(&ash::Device, vk::CommandBuffer),
    ) -> Result<(), String> {
        let what = "recording optical flow";
        // SAFETY: the caller made sure the card is done with `commands`.
        unsafe {
            self.device
                .begin_command_buffer(
                    commands,
                    &vk::CommandBufferBeginInfo::default()
                        .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
                )
                .map_err(failed(what))?;
            work(&self.device, commands);
            self.device
                .end_command_buffer(commands)
                .map_err(failed(what))
        }
    }

    unsafe fn submit(
        &self,
        queue: vk::Queue,
        commands: vk::CommandBuffer,
        wait: Option<vk::SemaphoreSubmitInfo<'_>>,
        signal: vk::SemaphoreSubmitInfo<'_>,
    ) -> Result<(), String> {
        let commands = [vk::CommandBufferSubmitInfo::default().command_buffer(commands)];
        let (waits, signals) = (wait.as_slice(), [signal]);
        let work = [vk::SubmitInfo2::default()
            .wait_semaphore_infos(waits)
            .command_buffer_infos(&commands)
            .signal_semaphore_infos(&signals)];
        let mut answer = Err(vk::Result::NOT_READY);
        // SAFETY: the device's own queue under its lock, with recorded commands.
        (self.queues.under)(&mut || {
            answer = unsafe { self.device.queue_submit2(queue, &work, vk::Fence::null()) };
        });
        answer.map_err(failed("submitting optical flow"))
    }

    /// A copy on the presenter's queue, behind what the presenter gave it before.
    unsafe fn submit_copy(
        &mut self,
        commands: vk::CommandBuffer,
        wait: Option<vk::SemaphoreSubmitInfo<'_>>,
    ) -> Result<(), String> {
        self.copied.last += 1;
        let signal = self.copied.info(vk::PipelineStageFlags2::ALL_COMMANDS);
        // SAFETY: the caller's recorded commands.
        let submitted = unsafe { self.submit(self.queues.main, commands, wait, signal) };
        if submitted.is_err() {
            // Nothing will ever raise it to that.
            self.copied.last -= 1;
        }
        submitted
    }

    fn over(&self, end: End) -> Result<bool, String> {
        // SAFETY: a live semaphore.
        unsafe { self.device.get_semaphore_counter_value(end.semaphore) }
            .map(|value| value >= end.last)
            .map_err(failed("optical flow's end"))
    }

    pub fn search(&self) -> Search {
        Search::NvidiaOpticalFlow
    }

    /// Where the presenter writes a picture's luma, `R8_UNORM` at the search's size, before
    /// [`Self::feed`]: a colour target, sampled or copied to, on its own queue.
    pub fn luma(&self) -> vk::Image {
        self.luma.image
    }

    /// The driver's vectors once [`Self::vectors`] says so: `R16G16_SINT`, for
    /// `reduce_motion.hlsl` with [`Self::reduce`], whose result is the contract's.
    pub fn found(&self) -> vk::Image {
        self.found.image
    }

    pub fn reduce(&self) -> Reduce {
        Reduce::new(self.size, GRID, SCALE)
    }

    /// Has `waker` called on a thread of its own whenever a search is over.
    pub fn wake(&mut self, waker: Waker) -> Result<(), String> {
        let (tell, told) = channel::<u64>();
        let (device, semaphore) = (self.device.clone(), self.searched.semaphore);
        let thread = std::thread::Builder::new()
            .name("FrameGenFlow".into())
            .spawn(move || {
                for value in told {
                    let (semaphores, values) = ([semaphore], [value]);
                    let wait = vk::SemaphoreWaitInfo::default()
                        .semaphores(&semaphores)
                        .values(&values);
                    // SAFETY: the semaphore lives until this thread was joined. Lost or late, the
                    // loop finds that out by itself.
                    let _ = unsafe { device.wait_semaphores(&wait, LAST_WAIT.as_nanos() as u64) };
                    waker();
                }
            })
            .map_err(|error| format!("no thread for optical flow's end: {error}"))?;
        self.wakes = Some(Wakes {
            tell: Some(tell),
            thread: Some(thread),
        });
        Ok(())
    }

    /// Whether [`Self::feed`] would take a picture now: the card is done with the last search and copy,
    /// the first one of all too, which readies the images.
    pub fn takes(&self) -> Result<bool, String> {
        Ok(self.over(self.searched)? && self.over(self.copied)?)
    }

    /// Takes the picture in [`Self::luma`] and starts comparing it with the one before.
    ///
    /// # Safety
    /// The presenter's work that wrote it was submitted to its queue before, and left it in
    /// SHADER_READ_ONLY_OPTIMAL.
    pub unsafe fn feed(&mut self) -> Result<Fed, String> {
        if !self.takes()? {
            self.forget();
            return Ok(Fed::Busy);
        }
        self.waiting = false;
        let slot = self.turn.next();
        let (luma, input) = (self.luma, self.inputs[slot]);
        // SAFETY: the card is done with everything here; the caller's contract for the luma.
        unsafe {
            self.record(self.copy_in, |device, commands| {
                copy(
                    device,
                    commands,
                    (luma, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL),
                    (input, vk::ImageLayout::GENERAL),
                    self.size,
                );
            })?;
            self.submit_copy(self.copy_in, None)?;
            if !self.turn.taken() {
                return Ok(Fed::First);
            }
            self.compare(slot)?;
        }
        self.waiting = true;
        if let Some(tell) = self.wakes.as_ref().and_then(|wakes| wakes.tell.as_ref()) {
            let _ = tell.send(self.searched.last);
        }
        Ok(Fed::Searching)
    }

    /// Submits the comparison of the picture in `slot` with the one before.
    ///
    /// # Safety
    /// The engine is idle.
    unsafe fn compare(&mut self, slot: usize) -> Result<(), String> {
        use vk::OpticalFlowSessionBindingPointNV as Point;
        let hints = if self.turn.hinted() {
            vk::OpticalFlowExecuteFlagsNV::empty()
        } else {
            vk::OpticalFlowExecuteFlagsNV::DISABLE_TEMPORAL_HINTS
        };
        // SAFETY: the caller's contract; the semaphores order the memory between the queues.
        unsafe {
            self.bind(Point::INPUT, self.inputs[slot])?;
            self.bind(Point::REFERENCE, self.inputs[slot ^ 1])?;
            self.record(self.search, |_, commands| {
                (self.calls.fp().cmd_optical_flow_execute_nv)(
                    commands,
                    self.session,
                    &vk::OpticalFlowExecuteInfoNV::default().flags(hints),
                );
            })?;
            let stage = vk::PipelineStageFlags2::OPTICAL_FLOW_NV;
            self.searched.last += 1;
            let submitted = self.submit(
                self.queues.flow,
                self.search,
                Some(self.copied.info(stage)),
                self.searched.info(stage),
            );
            if submitted.is_err() {
                self.searched.last -= 1;
            }
            submitted
        }
    }

    /// Whether the search last begun is over. If so its vectors are on their way into
    /// [`Self::found`], ahead of whatever the presenter submits from now on. Never waits, and true
    /// once a search.
    pub fn vectors(&mut self) -> Result<bool, String> {
        if !self.waiting || !self.over(self.searched)? {
            return Ok(false);
        }
        self.waiting = false;
        let (output, found, grid) = (self.output, self.found, self.found_size());
        let done = self.searched.info(vk::PipelineStageFlags2::COPY);
        // SAFETY: the last copy out was over before this search began (`feed`).
        unsafe {
            self.record(self.copy_out, |device, commands| {
                copy(
                    device,
                    commands,
                    (output, vk::ImageLayout::GENERAL),
                    (found, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL),
                    grid,
                );
            })?;
            self.submit_copy(self.copy_out, Some(done))?;
        }
        Ok(true)
    }

    /// Whether a search still runs, wanted or not.
    pub fn busy(&self) -> Result<bool, String> {
        self.over(self.searched).map(|over| !over)
    }

    /// The last picture, whose vectors were handed over, showed the same as the one before it: the next
    /// one is compared with that one. Without a hint: the driver's last vectors were of the repeat.
    pub fn again(&mut self) {
        self.turn.again();
        self.turn.without_hint();
    }

    /// The next picture does not follow the last one.
    pub fn forget(&mut self) {
        self.turn.forget();
        self.waiting = false;
    }

    /// Whether the card is done with all of it, waiting for that.
    fn ends(&self) -> bool {
        [self.copied, self.searched]
            .iter()
            .filter(|end| end.last > 0)
            .all(|end| {
                let (semaphores, values) = ([end.semaphore], [end.last]);
                let wait = vk::SemaphoreWaitInfo::default()
                    .semaphores(&semaphores)
                    .values(&values);
                // SAFETY: a live semaphore. A lost device is done with everything.
                !matches!(
                    unsafe {
                        self.device
                            .wait_semaphores(&wait, LAST_WAIT.as_nanos() as u64)
                    },
                    Err(vk::Result::TIMEOUT)
                )
            })
    }
}

impl Drop for Flow {
    fn drop(&mut self) {
        let over = self.ends();
        self.wakes = None;
        if !over {
            eprintln!("frame generation: optical flow does not end; its memory stays");
            return;
        }
        // SAFETY: the card is done with all of it, and nobody else has it. Null handles, of what
        // was never made, are ignored.
        unsafe {
            if self.session != vk::OpticalFlowSessionNV::null() {
                (self.calls.fp().destroy_optical_flow_session_nv)(
                    self.device.handle(),
                    self.session,
                    std::ptr::null(),
                );
            }
            for pool in self.pools {
                self.device.destroy_command_pool(pool, None);
            }
            for end in [self.copied, self.searched] {
                self.device.destroy_semaphore(end.semaphore, None);
            }
            for image in [
                self.luma,
                self.found,
                self.output,
                self.inputs[0],
                self.inputs[1],
            ] {
                self.device.destroy_image_view(image.view, None);
                self.device.destroy_image(image.image, None);
                self.device.free_memory(image.memory, None);
            }
        }
    }
}

const WHOLE: vk::ImageSubresourceRange = vk::ImageSubresourceRange {
    aspect_mask: vk::ImageAspectFlags::COLOR,
    base_mip_level: 0,
    level_count: 1,
    base_array_layer: 0,
    layer_count: 1,
};

type Use = (vk::ImageLayout, vk::PipelineStageFlags2, vk::AccessFlags2);

impl Image {
    /// Fills this with an image for both `families`, for the engine's `flow` if it has a part there.
    #[allow(clippy::too_many_arguments)]
    unsafe fn make(
        &mut self,
        device: &ash::Device,
        memory: &vk::PhysicalDeviceMemoryProperties,
        size: (u32, u32),
        format: vk::Format,
        usage: vk::ImageUsageFlags,
        flow: Option<vk::OpticalFlowUsageFlagsNV>,
        families: &[u32; 2],
    ) -> Result<(), String> {
        let what = "optical flow's images";
        let mut for_flow =
            vk::OpticalFlowImageFormatInfoNV::default().usage(flow.unwrap_or_default());
        let mut info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(format)
            .extent(vk::Extent3D {
                width: size.0,
                height: size.1,
                depth: 1,
            })
            .mip_levels(1)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(usage)
            .initial_layout(vk::ImageLayout::UNDEFINED);
        // One family twice is not a list the specification allows.
        if families[0] != families[1] {
            info = info
                .sharing_mode(vk::SharingMode::CONCURRENT)
                .queue_family_indices(families);
        }
        if flow.is_some() {
            info = info.push_next(&mut for_flow);
        }
        // SAFETY: the caller's device; the memory is bound once and freed after the image.
        unsafe {
            self.image = device.create_image(&info, None).map_err(failed(what))?;
            let needs = device.get_image_memory_requirements(self.image);
            let kind = memory
                .memory_types_as_slice()
                .iter()
                .enumerate()
                .position(|(index, kind)| {
                    needs.memory_type_bits & (1 << index) != 0
                        && kind
                            .property_flags
                            .contains(vk::MemoryPropertyFlags::DEVICE_LOCAL)
                })
                .ok_or("no memory for optical flow's images")?;
            self.memory = device
                .allocate_memory(
                    &vk::MemoryAllocateInfo::default()
                        .allocation_size(needs.size)
                        .memory_type_index(kind as u32),
                    None,
                )
                .map_err(failed(what))?;
            device
                .bind_image_memory(self.image, self.memory, 0)
                .map_err(failed(what))?;
            self.view = device
                .create_image_view(
                    &vk::ImageViewCreateInfo::default()
                        .image(self.image)
                        .view_type(vk::ImageViewType::TYPE_2D)
                        .format(format)
                        .subresource_range(WHOLE),
                    None,
                )
                .map_err(failed(what))?;
        }
        Ok(())
    }

    fn barrier(&self, from: Use, to: Use) -> vk::ImageMemoryBarrier2<'static> {
        vk::ImageMemoryBarrier2::default()
            .image(self.image)
            .subresource_range(WHOLE)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .old_layout(from.0)
            .src_stage_mask(from.1)
            .src_access_mask(from.2)
            .new_layout(to.0)
            .dst_stage_mask(to.1)
            .dst_access_mask(to.2)
    }
}

/// Copies all of `from` over `to`, each given with the layout it rests in and is left in.
///
/// # Safety
/// `commands` is being recorded, and both images are of its device and `size`.
unsafe fn copy(
    device: &ash::Device,
    commands: vk::CommandBuffer,
    (from, from_rests): (Image, vk::ImageLayout),
    (to, to_rests): (Image, vk::ImageLayout),
    size: (u32, u32),
) {
    use vk::{AccessFlags2 as Access, ImageLayout as Layout, PipelineStageFlags2 as Stage};
    let read = (
        Layout::TRANSFER_SRC_OPTIMAL,
        Stage::COPY,
        Access::TRANSFER_READ,
    );
    let write = (
        Layout::TRANSFER_DST_OPTIMAL,
        Stage::COPY,
        Access::TRANSFER_WRITE,
    );
    // Whatever wrote or read them before on this queue, and whatever comes after.
    let before = |rests| (rests, Stage::ALL_COMMANDS, Access::MEMORY_WRITE);
    let after = |rests| {
        (
            rests,
            Stage::ALL_COMMANDS,
            Access::MEMORY_READ | Access::MEMORY_WRITE,
        )
    };
    let layers = vk::ImageSubresourceLayers {
        aspect_mask: vk::ImageAspectFlags::COLOR,
        mip_level: 0,
        base_array_layer: 0,
        layer_count: 1,
    };
    let region = vk::ImageCopy::default()
        .src_subresource(layers)
        .dst_subresource(layers)
        .extent(vk::Extent3D {
            width: size.0,
            height: size.1,
            depth: 1,
        });
    let into = [
        from.barrier(before(from_rests), read),
        to.barrier(before(to_rests), write),
    ];
    let back = [
        from.barrier(read, after(from_rests)),
        to.barrier(write, after(to_rests)),
    ];
    // SAFETY: the caller's contract.
    unsafe {
        device.cmd_pipeline_barrier2(
            commands,
            &vk::DependencyInfo::default().image_memory_barriers(&into),
        );
        device.cmd_copy_image(commands, from.image, read.0, to.image, write.0, &[region]);
        device.cmd_pipeline_barrier2(
            commands,
            &vk::DependencyInfo::default().image_memory_barriers(&back),
        );
    }
}

#[cfg(test)]
mod fake;
#[cfg(test)]
mod tests;
