//! What becomes of a driver's answers, late ones and failures.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use nightjar_core::frame_gen::Trial;

use super::*;
use crate::stream::frame_gen::engine::tests::stand_in;
use crate::stream::frame_gen::sdl_gpu::tests::on_device;

const REFRESH_US: u64 = 8_333;

#[test]
#[ignore = "needs a Vulkan device"]
fn a_driver_that_fails_or_hangs_is_replaced_by_our_own_search() {
    on_device(|device| {
        for hangs in [false, true] {
            let mut shared = FrameGen::default();
            for (search, took) in [(Search::NvidiaOpticalFlow, 1), (Search::Shader, 2)] {
                shared.tried(Trial {
                    search,
                    size: (640, 384),
                    right: 1.0,
                    took: Duration::from_millis(took) / 4,
                });
            }
            let search = shared.choose(REFRESH_US);
            assert_eq!(search, Some(Search::NvidiaOpticalFlow));
            let size = (640, 384);
            let (driver, hand) = stand_in(device, size, [1.0, 1.0]);
            let gpu = SdlGpu::with_driver(device, size, driver).unwrap();
            let mut generator = Generator::Ready(Ready::new(gpu));
            let waker: Waker = Arc::new(|| {});
            generator.go_on(&mut shared, search, REFRESH_US, &waker);

            let picture = |generator: &mut Generator, number| {
                let Generator::Ready(ready) = generator else {
                    panic!("no generator");
                };
                let Ready { gpu, asked, .. } = ready.as_mut();
                let luma = device
                    .texture(
                        SDL_GPU_TEXTUREFORMAT_R8_UNORM,
                        SDL_GPU_TEXTUREUSAGE_SAMPLER,
                        size,
                        1,
                    )
                    .unwrap();
                // SAFETY: this thread's texture; SDL keeps it until its work is done.
                unsafe {
                    gpu.picture(number, luma, size, false).unwrap();
                    SDL_ReleaseGPUTexture(device.0, luma);
                }
                let since = Instant::now();
                *asked = gpu.searching().then_some(Asked { since });
            };
            picture(&mut generator, 1);
            picture(&mut generator, 2);
            generator.answer(&mut shared, 0, REFRESH_US, &waker);
            assert_eq!(shared.state(), Ok(search), "it may take its time");
            if hangs {
                let Generator::Ready(ready) = &mut generator else {
                    panic!("no generator");
                };
                ready.asked.as_mut().expect("a search").since -= STUCK * 2;
            } else {
                hand.fails.store(true, Ordering::Release);
            }
            generator.answer(&mut shared, 0, REFRESH_US, &waker);
            assert_eq!(shared.state(), Ok(Some(Search::Shader)));
            assert!(matches!(&generator, Generator::Ready(ready) if ready.asked.is_none()));
        }
    });
}
