//! Motion search with the NVIDIA Optical Flow engine (from Turing on) through the driver's own
//! library, `nvofapi64.dll`, on a Direct3D 11 device and a thread of its own.
//!
//! The types and the order of calls follow NVIDIA's public interface, version 5.0 (Windows driver 528.24
//! and later): `nvOpticalFlowCommon.h` and `nvOpticalFlowD3D11.h` in their MIT edition, and the
//! NVOFA Programming Guide. What is known of it comes from there and from [`fake`], a driver that
//! refuses what the documents forbid.
//!
//! The engine is asked how the *newest* picture's content moves to the one before (forward flow
//! from the input to the reference), one vector per 4x4 pixels, which every generation can do.
//! That is the contract's vector the other way round, in 1/32 pixels.

use std::ffi::{c_char, c_int, c_void};
use std::ptr;

#[cfg(windows)]
pub mod d3d11;
#[cfg(test)]
mod fake;

#[cfg(windows)]
pub use d3d11::Flow;

/// `NV_OF_API_VERSION` for 5.0: the major version from bit 4 on, the minor one below.
pub const API_VERSION: u32 = 5 << 4;
/// Pixels to a vector. Turing has only this one.
pub const GRID: u32 = 4;
/// From the engine's 1/32 pixels, newest to previous, to the contract's.
pub const SCALE: f32 = -1.0 / 32.0;
/// `DXGI_FORMAT_R8_UNORM` and `DXGI_FORMAT_R16G16_SINT`, plain so the rules are tested anywhere.
pub const FORMAT_LUMA: c_int = 61;
pub const FORMAT_VECTORS: c_int = 38;
const ERROR_TEXT: usize = 256;

type Status = c_int;
type Handle = *mut c_void;
const SUCCESS: Status = 0;

/// `NV_OF_CAPS`.
mod caps {
    pub const OUTPUT_GRID_SIZES: i32 = 0;
    pub const WIDTH_MIN: i32 = 4;
    pub const HEIGHT_MIN: i32 = 5;
    pub const WIDTH_MAX: i32 = 6;
    pub const HEIGHT_MAX: i32 = 7;
}
const MODE_OPTICAL_FLOW: c_int = 1;
/// `NV_OF_PERF_LEVEL_FAST`: a phone's worth of quality is plenty for 16-pixel blocks, and the
/// check looks at the pictures anyway.
const PERF_FAST: c_int = 20;
const USAGE_INPUT: c_int = 1;
const USAGE_OUTPUT: c_int = 2;
const BUFFER_GRAYSCALE8: c_int = 1;

/// `NV_OF_INIT_PARAMS`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct InitParams {
    width: u32,
    height: u32,
    out_grid_size: c_int,
    hint_grid_size: c_int,
    mode: c_int,
    perf_level: c_int,
    enable_external_hints: c_int,
    enable_output_cost: c_int,
    private_data: Handle,
    disparity_range: c_int,
    enable_roi: c_int,
    pred_direction: c_int,
    enable_global_flow: c_int,
    input_buffer_format: c_int,
}

/// `NV_OF_EXECUTE_INPUT_PARAMS`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct ExecuteInput {
    input_frame: Handle,
    reference_frame: Handle,
    external_hints: Handle,
    disable_temporal_hints: c_int,
    padding: u32,
    private_data: Handle,
    padding2: u32,
    num_rois: u32,
    roi_data: *mut c_void,
}

/// `NV_OF_EXECUTE_OUTPUT_PARAMS`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct ExecuteOutput {
    output_buffer: Handle,
    output_cost_buffer: Handle,
    private_data: Handle,
    backward_output_buffer: Handle,
    backward_output_cost_buffer: Handle,
    global_flow_buffer: Handle,
}

/// `NV_OF_D3D11_API_FUNCTION_LIST`, in the driver's order. `None` is a null pointer.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Functions {
    create: Option<unsafe extern "system" fn(*mut c_void, *mut c_void, *mut Handle) -> Status>,
    init: Option<unsafe extern "system" fn(Handle, *const InitParams) -> Status>,
    format_count: Option<unsafe extern "system" fn(Handle, c_int, c_int, *mut u32) -> Status>,
    formats: Option<unsafe extern "system" fn(Handle, c_int, c_int, *mut c_int) -> Status>,
    register: Option<unsafe extern "system" fn(Handle, *mut c_void, *mut Handle) -> Status>,
    unregister: Option<unsafe extern "system" fn(Handle) -> Status>,
    execute: Option<
        unsafe extern "system" fn(Handle, *const ExecuteInput, *mut ExecuteOutput) -> Status,
    >,
    destroy: Option<unsafe extern "system" fn(Handle) -> Status>,
    last_error: Option<unsafe extern "system" fn(Handle, *mut c_char, *mut u32) -> Status>,
    caps: Option<unsafe extern "system" fn(Handle, c_int, *mut u32, *mut u32) -> Status>,
}

type CreateInstance = unsafe extern "system" fn(u32, *mut Functions) -> Status;
type MaxVersion = unsafe extern "system" fn(*mut u32) -> Status;

/// `NV_OF_STATUS` in words.
fn status_name(status: Status) -> &'static str {
    match status {
        1 => "optical flow is not available",
        2 => "unsupported device",
        3 => "the device is gone",
        4 => "invalid pointer",
        5 => "invalid parameter",
        6 => "invalid call",
        7 => "invalid version",
        8 => "out of memory",
        9 => "not initialized",
        10 => "unsupported feature",
        11 => "generic error",
        _ => "unknown error",
    }
}

fn check(status: Status, what: &str) -> Result<(), String> {
    if status == SUCCESS {
        Ok(())
    } else {
        Err(format!("{what}: {} ({status})", status_name(status)))
    }
}

/// The driver's functions, every one of them there.
#[derive(Clone, Copy)]
struct Api {
    list: Functions,
}

macro_rules! call {
    ($api:expr, $name:ident ( $($argument:expr),* )) => {
        ($api.list.$name.expect("checked in Api::load"))($($argument),*)
    };
}

impl Api {
    /// Asks the driver for its functions.
    ///
    /// # Safety
    /// Both are the driver library's exports of these names, which stays loaded.
    unsafe fn load(
        create_instance: CreateInstance,
        max_version: Option<MaxVersion>,
    ) -> Result<Self, String> {
        if let Some(max_version) = max_version {
            let mut most = 0;
            // SAFETY: the export as declared, with an owned output.
            check(
                unsafe { max_version(&mut most) },
                "asking for the interface's version",
            )?;
            if most < API_VERSION {
                return Err(format!(
                    "the driver has optical flow {}.{}, this needs {}.{} (driver 528.24)",
                    most >> 4,
                    most & 15,
                    API_VERSION >> 4,
                    API_VERSION & 15
                ));
            }
        }
        let mut list = Functions::default();
        // SAFETY: the export as declared, with an owned output.
        check(
            unsafe { create_instance(API_VERSION, &mut list) },
            "NvOFAPICreateInstanceD3D11",
        )?;
        let whole = list.create.is_some()
            && list.init.is_some()
            && list.format_count.is_some()
            && list.formats.is_some()
            && list.register.is_some()
            && list.unregister.is_some()
            && list.execute.is_some()
            && list.destroy.is_some()
            && list.last_error.is_some()
            && list.caps.is_some();
        if !whole {
            return Err("the driver left functions out".into());
        }
        Ok(Self { list })
    }
}

/// An initialized optical flow session for one picture size.
struct Session {
    api: Api,
    handle: Handle,
    /// Registered resources, given back before the session ends.
    registered: Vec<Handle>,
}

impl Session {
    /// Opens a session on a Direct3D 11 device and its immediate context.
    ///
    /// # Safety
    /// `device` and `context` are live `ID3D11Device` and `ID3D11DeviceContext` pointers that
    /// outlive the session; every call comes from the context's thread, as the API has no locks.
    unsafe fn open(
        api: Api,
        device: *mut c_void,
        context: *mut c_void,
        size: (u32, u32),
    ) -> Result<Self, String> {
        let mut handle = ptr::null_mut();
        // SAFETY: the caller's contract and an owned output.
        check(
            unsafe { call!(api, create(device, context, &mut handle)) },
            "opening optical flow",
        )?;
        if handle.is_null() {
            return Err("opening optical flow: no session".into());
        }
        // From here on dropping it closes the driver's session.
        let session = Self {
            api,
            handle,
            registered: Vec::new(),
        };
        let grids = session.caps(caps::OUTPUT_GRID_SIZES)?;
        if !grids.contains(&GRID) {
            return Err(format!(
                "no vectors for {GRID}x{GRID} pixels, only {grids:?}"
            ));
        }
        for (edge, least, most) in [
            (size.0, caps::WIDTH_MIN, caps::WIDTH_MAX),
            (size.1, caps::HEIGHT_MIN, caps::HEIGHT_MAX),
        ] {
            let (least, most) = (session.cap(least)?, session.cap(most)?);
            if !(least..=most).contains(&edge) {
                return Err(format!(
                    "{}x{} is outside the driver's {least} to {most}",
                    size.0, size.1
                ));
            }
        }
        let params = InitParams {
            width: size.0,
            height: size.1,
            out_grid_size: GRID as c_int,
            hint_grid_size: 0,
            mode: MODE_OPTICAL_FLOW,
            perf_level: PERF_FAST,
            enable_external_hints: 0,
            enable_output_cost: 0,
            private_data: ptr::null_mut(),
            disparity_range: 0,
            enable_roi: 0,
            pred_direction: 0,
            enable_global_flow: 0,
            input_buffer_format: BUFFER_GRAYSCALE8,
        };
        // SAFETY: a live session and parameters that outlive the call.
        session.checked(unsafe { call!(api, init(handle, &params)) }, "NvOFInit")?;
        for (usage, format, what) in [
            (USAGE_INPUT, FORMAT_LUMA, "8-bit luma pictures"),
            (USAGE_OUTPUT, FORMAT_VECTORS, "16-bit vectors"),
        ] {
            if !session.formats(usage)?.contains(&format) {
                return Err(format!("the driver takes no {what}"));
            }
        }
        Ok(session)
    }

    /// `status` as a result, with the driver's own words for it.
    fn checked(&self, status: Status, what: &str) -> Result<(), String> {
        check(status, what).map_err(|error| {
            let mut text = [0u8; ERROR_TEXT];
            let mut size = ERROR_TEXT as u32;
            // SAFETY: a live session and a buffer of the size given, more than the 80 it asks for.
            let told = unsafe {
                call!(
                    self.api,
                    last_error(self.handle, text.as_mut_ptr().cast(), &mut size)
                )
            };
            let text = String::from_utf8_lossy(text.split(|&b| b == 0).next().unwrap_or(&[]))
                .trim()
                .to_string();
            if told == SUCCESS && !text.is_empty() {
                format!("{error}, \"{text}\"")
            } else {
                error
            }
        })
    }

    /// The values of a capability, asked for their number first.
    fn caps(&self, which: i32) -> Result<Vec<u32>, String> {
        const MAX_CAPS: usize = 64;
        let mut size = 0;
        // SAFETY: a live session; without a buffer the call only writes the number.
        let status = unsafe {
            call!(
                self.api,
                caps(self.handle, which, ptr::null_mut(), &mut size)
            )
        };
        self.checked(status, "NvOFGetCaps")?;
        let count = size as usize;
        if count == 0 {
            return Ok(Vec::new());
        }
        if count > MAX_CAPS {
            return Err(format!("NvOFGetCaps returned too many values ({size})"));
        }
        let mut values = vec![0; count];
        let mut populated = count as u32;
        // SAFETY: a live session and a buffer of the exact number just given.
        let status = unsafe {
            call!(
                self.api,
                caps(self.handle, which, values.as_mut_ptr(), &mut populated)
            )
        };
        self.checked(status, "NvOFGetCaps")?;
        values.truncate((populated as usize).min(values.len()));
        Ok(values)
    }

    fn cap(&self, which: i32) -> Result<u32, String> {
        self.caps(which)?
            .first()
            .copied()
            .ok_or_else(|| format!("no value for capability {which}"))
    }

    fn formats(&self, usage: c_int) -> Result<Vec<c_int>, String> {
        let mut count = 0;
        // SAFETY: a live session and an owned output.
        let status = unsafe {
            call!(
                self.api,
                format_count(self.handle, usage, MODE_OPTICAL_FLOW, &mut count)
            )
        };
        self.checked(status, "NvOFGetSurfaceFormatCountD3D11")?;
        let mut formats = vec![0; count.min(64) as usize];
        if formats.len() < count as usize || formats.is_empty() {
            return Ok(Vec::new());
        }
        // SAFETY: a live session and an array of the number just given.
        let status = unsafe {
            call!(
                self.api,
                formats(self.handle, usage, MODE_OPTICAL_FLOW, formats.as_mut_ptr())
            )
        };
        self.checked(status, "NvOFGetSurfaceFormatD3D11")?;
        Ok(formats)
    }

    /// Registers a texture; the result is what [`Self::run`] takes.
    ///
    /// # Safety
    /// `resource` is a live `ID3D11Resource` of the session's device that outlives the session.
    unsafe fn register(&mut self, resource: *mut c_void) -> Result<Handle, String> {
        let mut buffer = ptr::null_mut();
        // SAFETY: the caller's contract and an owned output.
        let status = unsafe { call!(self.api, register(self.handle, resource, &mut buffer)) };
        self.checked(status, "NvOFRegisterResourceD3D11")?;
        if buffer.is_null() {
            return Err("NvOFRegisterResourceD3D11: no buffer".into());
        }
        self.registered.push(buffer);
        Ok(buffer)
    }

    /// Queues one search. `related`: the last one compared the picture before `previous` with
    /// it, so its vectors help this one.
    ///
    /// # Safety
    /// The buffers come from [`Self::register`]; called on the context's thread.
    unsafe fn run(
        &self,
        newest: Handle,
        previous: Handle,
        vectors: Handle,
        related: bool,
    ) -> Result<(), String> {
        let input = ExecuteInput {
            input_frame: newest,
            reference_frame: previous,
            external_hints: ptr::null_mut(),
            disable_temporal_hints: c_int::from(!related),
            padding: 0,
            private_data: ptr::null_mut(),
            padding2: 0,
            num_rois: 0,
            roi_data: ptr::null_mut(),
        };
        let mut output = ExecuteOutput {
            output_buffer: vectors,
            output_cost_buffer: ptr::null_mut(),
            private_data: ptr::null_mut(),
            backward_output_buffer: ptr::null_mut(),
            backward_output_cost_buffer: ptr::null_mut(),
            global_flow_buffer: ptr::null_mut(),
        };
        // SAFETY: a live session and parameters that outlive the call.
        let status = unsafe { call!(self.api, execute(self.handle, &input, &mut output)) };
        self.checked(status, "NvOFExecute")
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        for buffer in self.registered.drain(..) {
            // SAFETY: registered with this live session and given back once.
            let status = unsafe { call!(self.api, unregister(buffer)) };
            if let Err(error) = check(status, "NvOFUnregisterResourceD3D11") {
                eprintln!("nightjar: frame generation: {error}");
            }
        }
        // SAFETY: a live session, closed once here.
        if let Err(error) = check(
            unsafe { call!(self.api, destroy(self.handle)) },
            "NvOFDestroy",
        ) {
            eprintln!("nightjar: frame generation: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{Fake, Fault};
    use super::*;

    /// A whole session as the presenter uses it: two inputs, one output, `pictures` searches.
    fn play(fake: &Fake, size: (u32, u32), pictures: usize) -> Result<(), String> {
        // SAFETY: the fake driver's own functions and resources, on this thread.
        unsafe {
            let api = Api::load(fake::create_instance, Some(fake::max_version))?;
            let mut session = Session::open(api, fake.device(), fake.context(), size)?;
            let inputs = [
                session.register(fake.texture(size, FORMAT_LUMA))?,
                session.register(fake.texture(size, FORMAT_LUMA))?,
            ];
            let grid = (size.0.div_ceil(GRID), size.1.div_ceil(GRID));
            let output = session.register(fake.texture(grid, FORMAT_VECTORS))?;
            for turn in 0..pictures {
                session.run(inputs[turn % 2], inputs[(turn + 1) % 2], output, turn > 0)?;
            }
        }
        Ok(())
    }

    #[test]
    fn a_whole_session_keeps_every_rule() {
        let fake = Fake::new();
        play(&fake, (1920, 1080), 3).unwrap();
        assert_eq!(
            fake.runs(),
            [false, true, true],
            "hints only from the second on"
        );
        assert_eq!(fake.left_open(), (0, 0), "sessions and buffers given back");
        assert_eq!(fake.broken(), Vec::<String>::new());
    }

    #[test]
    fn every_failing_call_ends_with_its_reason_and_leaves_nothing_open() {
        for (fault, reason) in [
            (Fault::MaxVersion(0x20), "has optical flow 2.0"),
            (Fault::MaxVersion(0x40), "has optical flow 4.0"),
            (Fault::NoFunction, "left functions out"),
            (Fault::At("instance", 7), "invalid version"),
            (Fault::At("create", 2), "unsupported device"),
            (Fault::NoSession, "no session"),
            (Fault::At("caps", 9), "not initialized"),
            (Fault::Grids(vec![1, 2]), "no vectors for 4x4"),
            (Fault::Grids(vec![]), "no vectors for 4x4"),
            (Fault::TooManyGrids, "too many values"),
            (Fault::At("init", 10), "unsupported feature"),
            (Fault::NoLumaInput, "takes no 8-bit luma"),
            (Fault::At("register", 8), "out of memory"),
            (Fault::At("execute", 3), "the device is gone"),
        ] {
            let fake = Fake::with(fault.clone());
            let error = play(&fake, (1920, 1080), 2).expect_err(reason);
            assert!(error.contains(reason), "{fault:?}: {error}");
            assert_eq!(fake.left_open(), (0, 0), "{fault:?}");
            assert_eq!(fake.broken(), Vec::<String>::new(), "{fault:?}");
        }
    }

    #[test]
    fn the_drivers_own_words_are_kept() {
        let fake = Fake::with(Fault::At("init", 5));
        let error = play(&fake, (1920, 1080), 1).unwrap_err();
        assert!(error.contains("the fake driver says no"), "{error}");
    }

    #[test]
    fn short_populated_caps_are_truncated_to_the_drivers_count() {
        let fake = Fake::with(Fault::ShortCaps);
        // SAFETY: fake driver functions and resources on this thread.
        unsafe {
            let api = Api::load(fake::create_instance, Some(fake::max_version)).unwrap();
            let session = Session::open(api, fake.device(), fake.context(), (1920, 1080)).unwrap();
            assert_eq!(
                session.caps(0).unwrap(),
                vec![2, 4],
                "caps must truncate to populated count rather than keeping trailing zeroes"
            );
        }
        play(&fake, (1920, 1080), 2).unwrap();
        assert_eq!(fake.left_open(), (0, 0));
        assert_eq!(fake.broken(), Vec::<String>::new());
    }

    #[test]
    fn sizes_outside_the_engines_are_refused_before_init() {
        for size in [(16, 1080), (1920, 8), (8192, 1080), (1920, 8192)] {
            let fake = Fake::new();
            let error = play(&fake, size, 1).unwrap_err();
            assert!(error.contains("outside the driver's"), "{error}");
            assert_eq!(fake.left_open(), (0, 0));
        }
    }

    /// The driver reads these by offset (64-bit).
    #[test]
    fn the_structures_are_the_headers() {
        use std::mem::{offset_of, size_of};
        assert_eq!(size_of::<Functions>(), 10 * size_of::<usize>());
        assert_eq!(offset_of!(InitParams, private_data), 32);
        assert_eq!(offset_of!(InitParams, pred_direction), 48);
        assert_eq!(offset_of!(InitParams, input_buffer_format), 56);
        assert_eq!(offset_of!(ExecuteInput, disable_temporal_hints), 24);
        assert_eq!(offset_of!(ExecuteInput, private_data), 32);
        assert_eq!(offset_of!(ExecuteInput, num_rois), 44);
        assert_eq!(offset_of!(ExecuteInput, roi_data), 48);
        assert_eq!(size_of::<ExecuteOutput>(), 48);
        assert_eq!(API_VERSION, 0x50);
    }
}
