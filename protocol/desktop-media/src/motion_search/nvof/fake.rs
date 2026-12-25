//! An optical flow driver that keeps NVIDIA's documented rules and nothing else: it refuses a
//! call out of order, an unknown version, a size, format or grid it does not list, a resource it
//! was not given, padding that is not zero. What it was told to fail, it fails. One a thread.

use std::cell::RefCell;
use std::collections::HashMap;

use super::*;

#[derive(Clone, Debug, PartialEq)]
pub enum Fault {
    /// The newest interface the driver knows.
    MaxVersion(u32),
    /// The driver leaves a function out of its list.
    NoFunction,
    /// The call of this name fails with this status.
    At(&'static str, Status),
    /// `NvCreateOpticalFlowD3D11` succeeds without a session.
    NoSession,
    /// The output grids the driver lists.
    Grids(Vec<u32>),
    /// The driver lists no 8-bit input.
    NoLumaInput,
}

#[derive(Default)]
struct SessionState {
    init: Option<InitParams>,
}

/// A stand-in's search on real textures: the newest, the previous, the vectors' and whether it may go on from
/// its last vectors. False fails the call.
#[cfg(windows)]
pub type Search = Box<dyn Fn(Handle, Handle, Handle, bool) -> bool>;

#[derive(Default)]
struct State {
    /// The device, its context and the textures are real ones, and this searches them.
    #[cfg(windows)]
    real: Option<Search>,
    fault: Option<Fault>,
    next: usize,
    sessions: HashMap<usize, SessionState>,
    /// Buffer to its session and texture.
    buffers: HashMap<usize, (usize, usize)>,
    textures: HashMap<usize, ((u32, u32), c_int)>,
    /// For each search, whether it took the last one's vectors as a hint.
    runs: Vec<bool>,
    broken: Vec<String>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

const DEVICE: usize = 0x1000;
const CONTEXT: usize = 0x2000;

/// Runs `call` unless the test wants it to fail; a broken rule is kept for the test to read.
fn answer(
    name: &'static str,
    call: impl FnOnce(&mut State) -> Result<(), (Status, String)>,
) -> Status {
    STATE.with_borrow_mut(|state| {
        if let Some(Fault::At(at, status)) = &state.fault
            && *at == name
        {
            return *status;
        }
        match call(state) {
            Ok(()) => SUCCESS,
            Err((status, why)) => {
                state.broken.push(format!("{name}: {why}"));
                status
            }
        }
    })
}

fn rule(holds: bool, status: Status, why: &str) -> Result<(), (Status, String)> {
    if holds {
        Ok(())
    } else {
        Err((status, why.into()))
    }
}

/// Whether this thread's driver works on real devices.
fn real(state: &State) -> bool {
    #[cfg(windows)]
    return state.real.is_some();
    #[cfg(not(windows))]
    {
        let _ = state;
        false
    }
}

/// Size and format of a real texture.
///
/// # Safety
/// `texture` is a live Direct3D 11 texture.
#[cfg(windows)]
unsafe fn measured(texture: *mut c_void) -> ((u32, u32), c_int) {
    use windows::Win32::Graphics::Direct3D11::{D3D11_TEXTURE2D_DESC, ID3D11Texture2D};
    use windows::core::Interface;
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: the caller's contract.
    unsafe {
        ID3D11Texture2D::from_raw_borrowed(&texture)
            .expect("no texture")
            .GetDesc(&mut desc);
    }
    ((desc.Width, desc.Height), desc.Format.0)
}

fn session(state: &mut State, handle: Handle) -> Result<&mut SessionState, (Status, String)> {
    state
        .sessions
        .get_mut(&(handle as usize))
        .ok_or((4, "an unknown session".into()))
}

/// The driver for one test.
pub struct Fake;

impl Fake {
    pub fn new() -> Self {
        STATE.set(State {
            next: 0x10_000,
            ..Default::default()
        });
        Self
    }

    pub fn with(fault: Fault) -> Self {
        let fake = Self::new();
        STATE.with_borrow_mut(|state| state.fault = Some(fault));
        fake
    }

    /// Keeps the same rules for a real device, whose textures `search` gets. It stays with this thread.
    #[cfg(windows)]
    pub fn real(search: Search) {
        let _ = Self::new();
        STATE.with_borrow_mut(|state| state.real = Some(search));
    }

    pub fn device(&self) -> *mut c_void {
        DEVICE as _
    }

    pub fn context(&self) -> *mut c_void {
        CONTEXT as _
    }

    pub fn texture(&self, size: (u32, u32), format: c_int) -> *mut c_void {
        STATE.with_borrow_mut(|state| {
            state.next += 1;
            state.textures.insert(state.next, (size, format));
            state.next as _
        })
    }

    pub fn runs(&self) -> Vec<bool> {
        STATE.with_borrow(|state| state.runs.clone())
    }

    /// Sessions and buffers never given back.
    pub fn left_open(&self) -> (usize, usize) {
        STATE.with_borrow(|state| (state.sessions.len(), state.buffers.len()))
    }

    pub fn broken(&self) -> Vec<String> {
        STATE.with_borrow(|state| state.broken.clone())
    }
}

pub unsafe extern "system" fn max_version(version: *mut u32) -> Status {
    STATE.with_borrow(|state| {
        let most = match &state.fault {
            Some(Fault::MaxVersion(most)) => *most,
            _ => 0x50,
        };
        // SAFETY: the caller's output.
        unsafe { *version = most };
    });
    SUCCESS
}

pub unsafe extern "system" fn create_instance(version: u32, list: *mut Functions) -> Status {
    answer("instance", |state| {
        rule(version == 0x50, 7, "not version 5.0")?;
        let functions = Functions {
            create: Some(create),
            init: Some(init),
            format_count: Some(format_count),
            formats: Some(formats),
            register: Some(register),
            unregister: Some(unregister),
            execute: (state.fault != Some(Fault::NoFunction)).then_some(execute as _),
            destroy: Some(destroy),
            last_error: Some(last_error),
            caps: Some(capability),
        };
        // SAFETY: the caller's output.
        unsafe { *list = functions };
        Ok(())
    })
}

unsafe extern "system" fn create(
    device: *mut c_void,
    context: *mut c_void,
    out: *mut Handle,
) -> Status {
    answer("create", |state| {
        let given = |handle: *mut c_void, known| match real(state) {
            true => !handle.is_null(),
            false => handle as usize == known,
        };
        rule(given(device, DEVICE), 4, "not the device")?;
        rule(given(context, CONTEXT), 4, "not its immediate context")?;
        if state.fault == Some(Fault::NoSession) {
            return Ok(());
        }
        state.next += 1;
        state.sessions.insert(state.next, SessionState::default());
        // SAFETY: the caller's output.
        unsafe { *out = state.next as _ };
        Ok(())
    })
}

unsafe extern "system" fn capability(
    handle: Handle,
    which: c_int,
    values: *mut u32,
    size: *mut u32,
) -> Status {
    answer("caps", |state| {
        session(state, handle)?;
        let answer = match which {
            0 => match &state.fault {
                Some(Fault::Grids(grids)) => grids.clone(),
                _ => vec![4],
            },
            4 => vec![32],
            5 => vec![32],
            6 | 7 => vec![4096],
            _ => return Err((5, "an unknown capability".into())),
        };
        // SAFETY: the caller's outputs; the values only when it said it has room for them.
        unsafe {
            if !values.is_null() {
                rule(*size as usize >= answer.len(), 5, "too little room")?;
                ptr::copy_nonoverlapping(answer.as_ptr(), values, answer.len());
            }
            *size = answer.len() as u32;
        }
        Ok(())
    })
}

unsafe extern "system" fn init(handle: Handle, params: *const InitParams) -> Status {
    answer("init", |state| {
        // SAFETY: the caller's structure.
        let params = unsafe { *params };
        let grids = match &state.fault {
            Some(Fault::Grids(grids)) => grids.clone(),
            _ => vec![4],
        };
        let session = session(state, handle)?;
        rule(session.init.is_none(), 6, "initialized twice")?;
        rule(
            (32..=4096).contains(&params.width) && (32..=4096).contains(&params.height),
            5,
            "a size outside the capabilities",
        )?;
        rule(
            grids.contains(&(params.out_grid_size as u32)),
            5,
            "a grid not listed",
        )?;
        rule(params.mode == 1, 5, "not optical flow")?;
        rule(
            [5, 10, 20].contains(&params.perf_level),
            5,
            "an unknown speed",
        )?;
        rule(params.private_data.is_null(), 5, "private data is reserved")?;
        rule(params.disparity_range == 0, 5, "a stereo range")?;
        rule([0, 2].contains(&params.pred_direction), 5, "a direction")?;
        rule(params.input_buffer_format == 1, 5, "not 8-bit luma")?;
        rule(
            params.enable_external_hints == 0 || params.hint_grid_size >= params.out_grid_size,
            5,
            "hints finer than the output",
        )?;
        session.init = Some(params);
        Ok(())
    })
}

/// Formats by usage: input R8 and NV12 and BGRA8, output 16-bit pairs.
fn listed(state: &State, usage: c_int) -> Vec<c_int> {
    match usage {
        1 if state.fault == Some(Fault::NoLumaInput) => vec![103, 87],
        1 => vec![61, 103, 87],
        2 => vec![38],
        _ => vec![],
    }
}

unsafe extern "system" fn format_count(
    handle: Handle,
    usage: c_int,
    mode: c_int,
    count: *mut u32,
) -> Status {
    answer("format_count", |state| {
        rule(session(state, handle)?.init.is_some(), 9, "before init")?;
        rule(mode == 1, 5, "not optical flow")?;
        // SAFETY: the caller's output.
        unsafe { *count = listed(state, usage).len() as u32 };
        Ok(())
    })
}

unsafe extern "system" fn formats(
    handle: Handle,
    usage: c_int,
    mode: c_int,
    out: *mut c_int,
) -> Status {
    answer("formats", |state| {
        rule(session(state, handle)?.init.is_some(), 9, "before init")?;
        rule(mode == 1, 5, "not optical flow")?;
        let formats = listed(state, usage);
        // SAFETY: the caller made room for the number it was given.
        unsafe { ptr::copy_nonoverlapping(formats.as_ptr(), out, formats.len()) };
        Ok(())
    })
}

unsafe extern "system" fn register(
    handle: Handle,
    resource: *mut c_void,
    out: *mut Handle,
) -> Status {
    answer("register", |state| {
        rule(session(state, handle)?.init.is_some(), 9, "before init")?;
        let texture = resource as usize;
        #[cfg(windows)]
        if real(state) {
            // SAFETY: the caller registers a live texture.
            let measured = unsafe { measured(resource) };
            state.textures.insert(texture, measured);
        }
        rule(
            state.textures.contains_key(&texture),
            4,
            "not a texture of the device",
        )?;
        state.next += 1;
        state.buffers.insert(state.next, (handle as usize, texture));
        // SAFETY: the caller's output.
        unsafe { *out = state.next as _ };
        Ok(())
    })
}

unsafe extern "system" fn unregister(buffer: Handle) -> Status {
    answer("unregister", |state| {
        let Some((owner, _)) = state.buffers.remove(&(buffer as usize)) else {
            return Err((4, "an unknown buffer".into()));
        };
        rule(
            state.sessions.contains_key(&owner),
            6,
            "after its session was closed",
        )
    })
}

unsafe extern "system" fn execute(
    handle: Handle,
    input: *const ExecuteInput,
    output: *mut ExecuteOutput,
) -> Status {
    answer("execute", |state| {
        // SAFETY: the caller's structures.
        let (input, output) = unsafe { (*input, *output) };
        let init = session(state, handle)?
            .init
            .ok_or((9, "before init".to_string()))?;
        let texture = |buffer: Handle| {
            state
                .buffers
                .get(&(buffer as usize))
                .filter(|(owner, _)| *owner == handle as usize)
                .map(|(_, texture)| state.textures[texture])
                .ok_or((4, "a buffer never registered here".to_string()))
        };
        let grid = init.out_grid_size as u32;
        let picture = ((init.width, init.height), 61);
        rule(texture(input.input_frame)? == picture, 5, "the newest")?;
        rule(
            texture(input.reference_frame)? == picture,
            5,
            "the previous",
        )?;
        rule(
            texture(output.output_buffer)?
                == ((init.width.div_ceil(grid), init.height.div_ceil(grid)), 38),
            5,
            "the vectors' texture",
        )?;
        rule(
            input.input_frame != input.reference_frame,
            5,
            "a picture against itself",
        )?;
        rule(
            input.padding == 0 && input.padding2 == 0,
            5,
            "padding must be 0",
        )?;
        rule(
            input.private_data.is_null() && output.private_data.is_null(),
            5,
            "private data is reserved",
        )?;
        rule(
            input.external_hints.is_null() && input.num_rois == 0 && input.roi_data.is_null(),
            5,
            "hints or regions that init did not switch on",
        )?;
        rule(
            output.output_cost_buffer.is_null()
                && output.backward_output_buffer.is_null()
                && output.backward_output_cost_buffer.is_null()
                && output.global_flow_buffer.is_null(),
            5,
            "an output that init did not switch on",
        )?;
        let hinted = input.disable_temporal_hints == 0;
        state.runs.push(hinted);
        #[cfg(windows)]
        if let Some(search) = &state.real {
            let of = |buffer: Handle| state.buffers[&(buffer as usize)].1 as Handle;
            let found = search(
                of(input.input_frame),
                of(input.reference_frame),
                of(output.output_buffer),
                hinted,
            );
            rule(found, 1, "the stand-in's search failed")?;
        }
        Ok(())
    })
}

unsafe extern "system" fn destroy(handle: Handle) -> Status {
    answer("destroy", |state| {
        rule(
            !state
                .buffers
                .values()
                .any(|(owner, _)| *owner == handle as usize),
            6,
            "with buffers still registered",
        )?;
        state
            .sessions
            .remove(&(handle as usize))
            .map(|_| ())
            .ok_or((4, "an unknown session".into()))
    })
}

unsafe extern "system" fn last_error(handle: Handle, text: *mut c_char, size: *mut u32) -> Status {
    answer("last_error", |state| {
        session(state, handle)?;
        let says = c"the fake driver says no".to_bytes_with_nul();
        // SAFETY: the caller's buffer of the size it gave.
        unsafe {
            rule(*size >= 80, 5, "less than 80 characters")?;
            ptr::copy_nonoverlapping(says.as_ptr(), text.cast(), says.len());
            *size = says.len() as u32 - 1;
        }
        Ok(())
    })
}
