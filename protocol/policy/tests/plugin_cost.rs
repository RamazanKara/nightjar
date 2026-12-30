//! Isolated allocator for launcher startup and the cached value read by Control Center.

use nightjar_policy::plugin::{Choice, Event, Options, State, resolve};
use std::alloc::{GlobalAlloc, Layout, System};
use std::hint::black_box;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

struct Count;
static ALLOCATIONS: AtomicUsize = AtomicUsize::new(0);

#[global_allocator]
static ALLOCATOR: Count = Count;

// SAFETY: all requests go straight to System, with the original layout.
unsafe impl GlobalAlloc for Count {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[test]
fn plugin_start_and_cached_look() {
    let o = Options::default();
    let mut state = State {
        saved: Choice {
            id: "showcase".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    let start = Instant::now();
    for _ in 0..100 {
        state.apply(Event::Start, 0, false);
        black_box(resolve(state.active(), &o).unwrap().unwrap());
        state.apply(Event::Healthy, 60_000, false);
    }
    eprintln!(
        "100 Showcase starts (arm + resolve + healthy) in {:?}",
        start.elapsed()
    );
    let look = resolve(state.active(), &o).unwrap().unwrap();
    let before = ALLOCATIONS.load(Ordering::Relaxed);
    // No clock, registry, JNI or policy callback is needed to read the cached look.
    for _ in 0..100_000 {
        black_box(black_box(&look).colors);
    }
    assert_eq!(ALLOCATIONS.load(Ordering::Relaxed), before);
}
