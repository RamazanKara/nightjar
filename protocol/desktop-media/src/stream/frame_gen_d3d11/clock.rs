//! GPU time of frame generation's work, read when the card has it, never waited for.

use std::time::Duration;

use windows::Win32::Foundation::S_OK;
use windows::Win32::Graphics::Direct3D11::*;
use windows::core::Interface;

use crate::motion_search::d3d11::fail;

/// The queries of one measurement.
struct Span {
    steady: ID3D11Query,
    begin: ID3D11Query,
    end: ID3D11Query,
}

/// Measurements that may be on the card at once.
const SPANS: usize = 4;

pub struct Clock {
    spans: Vec<Span>,
    /// The span to begin next, and how many before it were not read yet.
    next: usize,
    waiting: usize,
    /// A measurement runs. Without a free span the work goes on untimed.
    running: bool,
}

impl Clock {
    /// # Safety
    /// `device` is live.
    pub unsafe fn new(device: &ID3D11Device) -> Result<Self, String> {
        let query = |kind| {
            let mut made = None;
            // SAFETY: the caller's contract and an owned output.
            unsafe {
                device.CreateQuery(
                    &D3D11_QUERY_DESC {
                        Query: kind,
                        MiscFlags: 0,
                    },
                    Some(&mut made),
                )
            }
            .map_err(fail("a GPU clock"))?;
            made.ok_or_else(|| "no GPU clock".to_string())
        };
        let span = || {
            Ok::<_, String>(Span {
                steady: query(D3D11_QUERY_TIMESTAMP_DISJOINT)?,
                begin: query(D3D11_QUERY_TIMESTAMP)?,
                end: query(D3D11_QUERY_TIMESTAMP)?,
            })
        };
        Ok(Self {
            spans: (0..SPANS).map(|_| span()).collect::<Result<_, _>>()?,
            next: 0,
            waiting: 0,
            running: false,
        })
    }

    /// # Safety
    /// `context` is this device's immediate context, on its thread, as for all of these.
    pub unsafe fn begin(&mut self, context: &ID3D11DeviceContext) {
        self.running = self.waiting < SPANS;
        if self.running {
            let span = &self.spans[self.next];
            // SAFETY: the caller's contract.
            unsafe {
                context.Begin(&span.steady);
                context.End(&span.begin);
            }
        }
    }

    /// # Safety
    /// As [`Self::begin`].
    pub unsafe fn end(&mut self, context: &ID3D11DeviceContext) {
        if !std::mem::take(&mut self.running) {
            return;
        }
        let span = &self.spans[self.next];
        // SAFETY: the caller's contract.
        unsafe {
            context.End(&span.end);
            context.End(&span.steady);
        }
        self.next = (self.next + 1) % SPANS;
        self.waiting += 1;
    }

    /// The newest measurement that is over, if one is since the last call.
    ///
    /// # Safety
    /// As [`Self::begin`].
    pub unsafe fn read(&mut self, context: &ID3D11DeviceContext) -> Option<Duration> {
        let mut newest = None;
        while self.waiting > 0 {
            let span = &self.spans[(self.next + SPANS - self.waiting) % SPANS];
            let mut steady = D3D11_QUERY_DATA_TIMESTAMP_DISJOINT::default();
            let (mut begin, mut end) = (0u64, 0u64);
            // SAFETY: the caller's contract; each answer is written into a value of its type.
            let over = unsafe {
                answered(context, &span.steady, &mut steady)
                    && answered(context, &span.begin, &mut begin)
                    && answered(context, &span.end, &mut end)
            };
            if !over {
                break;
            }
            self.waiting -= 1;
            if !steady.Disjoint.as_bool() && steady.Frequency > 0 {
                newest = Some(Duration::from_secs_f64(
                    end.saturating_sub(begin) as f64 / steady.Frequency as f64,
                ));
            }
        }
        newest
    }
}

/// Whether `query` has its answer, written into `out`. Never waits.
///
/// # Safety
/// `T` is the query's answer; the rest as [`Clock::begin`].
unsafe fn answered<T>(context: &ID3D11DeviceContext, query: &ID3D11Query, out: &mut T) -> bool {
    // SAFETY: the caller's contract. Asked through the table, because the wrapper takes `S_FALSE`
    // (no answer yet) for success.
    unsafe {
        (Interface::vtable(context).GetData)(
            context.as_raw(),
            query.as_raw(),
            std::ptr::from_mut(out).cast(),
            std::mem::size_of::<T>() as u32,
            D3D11_ASYNC_GETDATA_DONOTFLUSH.0 as u32,
        ) == S_OK
    }
}
