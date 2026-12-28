//! The shared passes on this machine's Vulkan device: our search finds the known motion, and a
//! predicted picture's planes are the picture's own, moved.

use super::*;
use nightjar_core::frame_gen::{MIN_RIGHT, Method, phase};

/// Runs `test` on a device of its own.
pub(in crate::stream::frame_gen) fn on_device(test: impl FnOnce(Device)) {
    let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
    // SAFETY: made and destroyed here, on one thread at a time.
    unsafe {
        SDL_SetHint(SDL_HINT_VIDEO_DRIVER, c"offscreen".as_ptr());
        assert!(SDL_Init(SDL_INIT_VIDEO), "{}", crate::sdl::error());
        let device = SDL_CreateGPUDevice(SDL_GPU_SHADERFORMAT_SPIRV, false, c"vulkan".as_ptr());
        assert!(!device.is_null(), "{}", crate::sdl::error());
        test(Device(device));
        SDL_WaitForGPUIdle(device);
        SDL_DestroyGPUDevice(device);
    }
}

#[test]
#[ignore = "needs a Vulkan device"]
fn our_own_search_finds_the_known_motion() {
    on_device(|device| {
        // SAFETY: the live device, which outlives what comes of it.
        let prepared = |refresh_us| {
            let refresh = Duration::from_micros(refresh_us);
            // SAFETY: as above.
            let mut preparing =
                unsafe { Preparing::new(device.0, (1920, 1080), refresh, Method::Own) }.unwrap();
            let done = loop {
                if let Some(done) = preparing.take() {
                    break done.unwrap();
                }
                std::thread::sleep(Duration::from_millis(1));
            };
            assert!(preparing.take().is_none(), "handed over once");
            done
        };
        // A screen no graphics chip is fast enough for: every size is tried, and right at each.
        let (gpu, trials) = prepared(10);
        eprintln!("own search, luma and check: {trials:?}");
        let sizes: Vec<_> = trials.iter().map(|t| t.size).collect();
        assert_eq!(sizes, [(1920, 1080), (1280, 720), (960, 540)]);
        for trial in &trials {
            assert_eq!(trial.search, Search::Shader);
            assert!(trial.right >= MIN_RIGHT, "{trial:?}");
            assert!(trial.took > Duration::ZERO, "{trial:?}");
        }
        drop(gpu);
        let (mut gpu, trials) = prepared(1_000_000);
        assert_eq!(trials.len(), 1);
        assert_eq!(gpu.textures.size, (1920, 1080));

        // The clock measures a stream's work without anybody waiting for it.
        let picture = upload(device, &vec![90; 1920 * 1080], (1920, 1080)).unwrap();
        let shape = Shape {
            luma: (1920, 1080),
            chroma: (960, 540),
            deep: false,
            paired: false,
        };
        // SAFETY: this thread's textures of the live device.
        unsafe {
            for number in 0..200 {
                let found = gpu
                    .picture(number, picture.1[0], (1920, 1080), false)
                    .unwrap();
                assert_eq!(found, number > 0);
                if found {
                    gpu.moved(number, [picture.1[0]; 3], shape, (1920, 1080), 0.5)
                        .unwrap()
                        .expect("its motion is kept");
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            SDL_WaitForGPUIdle(device.0);
        }
        std::thread::sleep(Duration::from_millis(50));
        let took = gpu.took_us().expect("the work was measured");
        eprintln!("search, check and a picture at 1080p: {took} us");
        assert!(took > 0);
        gpu.forget();
        // SAFETY: as above.
        let found = unsafe { gpu.picture(200, picture.1[0], (1920, 1080), false) };
        assert_eq!(found, Ok(false), "nothing to compare after a gap");
    });
}

/// A luma plane of another picture, in the shape of a generator's.
fn upload_grey(device: Device, shape: Shape) -> Planes {
    let (width, height) = shape.luma;
    upload(device, &vec![40; (width * height) as usize], shape.luma).unwrap()
}

/// The bytes of a one-byte plane.
pub(in crate::stream::frame_gen) fn read(
    device: Device,
    texture: Texture,
    size: (u32, u32),
) -> Vec<u8> {
    read_bytes(device, texture, size, 1)
}

fn read_bytes(
    device: Device,
    texture: Texture,
    (width, height): (u32, u32),
    texel: u32,
) -> Vec<u8> {
    // SAFETY: a live device and texture; the buffer is as large as what is copied.
    unsafe {
        let buffer = SDL_CreateGPUTransferBuffer(
            device.0,
            &SDL_GPUTransferBufferCreateInfo {
                usage: SDL_GPU_TRANSFERBUFFERUSAGE_DOWNLOAD,
                size: width * height * texel,
                ..Default::default()
            },
        );
        let commands = device.commands().unwrap();
        let copy = SDL_BeginGPUCopyPass(commands);
        SDL_DownloadFromGPUTexture(
            copy,
            &SDL_GPUTextureRegion {
                texture,
                w: width,
                h: height,
                d: 1,
                ..Default::default()
            },
            &SDL_GPUTextureTransferInfo {
                transfer_buffer: buffer,
                ..Default::default()
            },
        );
        SDL_EndGPUCopyPass(copy);
        assert!(device.submit_fenced(commands).unwrap().wait());
        let mapped = SDL_MapGPUTransferBuffer(device.0, buffer, false).cast::<u8>();
        let bytes = std::slice::from_raw_parts(mapped, (width * height * texel) as usize).to_vec();
        SDL_UnmapGPUTransferBuffer(device.0, buffer);
        SDL_ReleaseGPUTransferBuffer(device.0, buffer);
        bytes
    }
}

#[test]
#[ignore = "needs a Vulkan device"]
fn parallax_uses_supported_layers_and_leaves_out_the_camera_once() {
    on_device(|device| {
        let size = (272, 144);
        let gpu = SdlGpu::new(device, Pipelines::new(device).unwrap(), size).unwrap();
        let t = &gpu.textures;
        // Six blocks to the right of centre, on its row. Two supporting blocks per side.
        let at = 4 * 17 + 14;
        let upload_xy = |values: &[[f32; 2]], size| {
            let bytes: Vec<_> = values
                .as_flattened()
                .iter()
                .flat_map(|x| x.to_ne_bytes())
                .collect();
            upload_as(device, SDL_GPU_TEXTUREFORMAT_R32G32_FLOAT, &bytes, size).unwrap()
        };
        let finish = |flow: [f32; 5], camera: f32, flags: u32, confident: bool| {
            let mut field = [[0.0, 0.0]; 17 * 9];
            for (p, x) in field[at - 2..=at + 2].iter_mut().zip(flow) {
                p[0] = x;
            }
            let mut votes = [[1.0, 0.0]; 17 * 9];
            if !confident {
                votes[at] = [0.0, 1.0];
            }
            let filled = upload_xy(&field, t.blocks);
            let gate = upload_xy(&votes, t.blocks);
            let middle = upload_xy(&[[camera, 0.0]], (1, 1));
            let inputs = [filled.1[0], gate.1[0], middle.1[0]];
            let commands = device.commands().unwrap();
            let pass = Step(Pass::Finish, &inputs, t.motion[0], t.blocks);
            // SAFETY: this thread's textures and command buffer on the live device.
            unsafe {
                gpu.run(commands, &pass, 0, flags);
                assert!(device.submit_fenced(commands).unwrap().wait());
            }
            let bytes = read_bytes(device, t.motion[0], t.blocks, 8);
            let value = |i| half(u16::from_ne_bytes(bytes.as_chunks::<2>().0[4 * at + i]));
            let pixels = |v: f32| (v * size.0 as f32).round() as i32;
            let (x, z) = (value(0), value(2));
            if flags == LESS_CAMERA {
                assert!(z > 1.0);
                [pixels((z - 4.0) / 16.0), pixels(x)]
            } else {
                [pixels(x), pixels(z)]
            }
        };
        // The 11-pixel measurement lies closer to the 12-pixel surface than to the 4-pixel one.
        let strafe = [4.0, 4.0, 11.0, 12.0, 12.0];
        for flags in [0, LESS_CAMERA] {
            assert_eq!(finish(strafe, 4.0, flags, true), [12, 8]);
            assert_eq!(finish(strafe, 4.0, flags, false), [11, 7]);
        }
        let reversed = strafe.map(|v| -v);
        assert_eq!(finish(reversed, -4.0, 0, true), [-12, -8]);
        assert_eq!(finish(reversed, 4.0, 0, true), [-11, -15]);
        // Forward motion. On each plane, displacement scales with distance from centre.
        let forward = [4.0, 5.0, 11.0, 14.0, 16.0];
        assert_eq!(finish(forward, 0.0, 0, true), [12, 12]);
        assert_eq!(finish(forward.map(|v| -v), 0.0, 0, true), [-12, -12]);
        // An unsupported edge and a midpoint with no preferred layer retain their motion.
        assert_eq!(finish([4.0, 4.0, 10.0, 12.0, 4.0], 4.0, 0, true), [10, 6]);
        assert_eq!(finish([4.0, 4.0, 8.0, 12.0, 12.0], 4.0, 0, true), [8, 4]);
    });
}

#[test]
#[ignore = "needs a Vulkan device"]
fn a_pan_leaves_only_the_motion_of_the_foreground() {
    on_device(|device| {
        const W: usize = TEST_WIDTH;
        const H: usize = TEST_HEIGHT;
        let size = (W as u32, H as u32);
        let (noise, _) = test_pictures();
        // Pan four pixels per picture with and without a faster square. Keep
        // the one-pixel case small so it barely shifts the camera estimate.
        // Each set bit hides a row of texture behind a constant stripe.
        // The eight-row pattern hides every ordinary pan probe.
        const CHECKER: u16 = 0xa969;
        for (extra, side, plain_rows, flicker) in [
            (1, 64, 0, false),
            (8, 128, 0, false),
            (8, 128, 0x9999, false),
            (8, 128, 0x6969, false),
            // A checkerboard leaves the last probe as the only evidence.
            (8, 128, CHECKER, false),
            // The same stripes move with the camera, with and without
            // one luma code of flicker on the textured rows.
            (0, 128, 0x6969, false),
            (0, 128, 0x6969, true),
            (0, 0, 0, false),
        ] {
            let mut gpu = SdlGpu::new(device, Pipelines::new(device).unwrap(), size).unwrap();
            for step in 0..5 {
                let left = 192 + (4 + extra) * step;
                let picture: Vec<_> = (0..W * H)
                    .map(|at| {
                        let (x, y) = (at % W, at / W);
                        if (left..left + side).contains(&x) && (128..128 + side).contains(&y) {
                            let row = y % BLOCK;
                            let checker = plain_rows == CHECKER
                                && row == 14
                                && ((x - left) / BLOCK + y / BLOCK).is_multiple_of(2);
                            if checker || plain_rows & (1 << row) != 0 {
                                96
                            } else {
                                let luma = noise[y * W + x - left];
                                luma.saturating_add(u8::from(flicker && step & 1 != 0))
                            }
                        } else {
                            noise[y * W + (x + W - 4 * step) % W]
                        }
                    })
                    .collect();
                let texture = upload(device, &picture, size).unwrap();
                let less_camera = step == 4;
                // SAFETY: this thread's texture of the live device.
                unsafe { gpu.picture(step as u32, texture.1[0], size, less_camera) }.unwrap();
                if step < 3 {
                    continue;
                }

                // Both finish layouts after warmup. Check every block of the pan,
                // including the exposed edge. For the square check its centre,
                // clear of the occlusions at its edges.
                let t = &gpu.textures;
                let bytes = read_bytes(device, t.motion[gpu.turn().0], t.blocks, 8);
                let values = bytes.as_chunks::<2>().0;
                for (at, v) in values.as_chunks::<4>().0.iter().enumerate() {
                    let x = at % (W / BLOCK) * BLOCK + BLOCK / 2;
                    let y = at / (W / BLOCK) * BLOCK + BLOCK / 2;
                    let inside = |start| start + side / 4..start + 3 * side / 4;
                    if extra > 0 && !(inside(left).contains(&x) && inside(128).contains(&y)) {
                        continue;
                    }
                    assert_eq!(half(u16::from_ne_bytes(v[2])) > 1.0, less_camera);
                    let channel = if less_camera { 0 } else { 2 };
                    let dx = half(u16::from_ne_bytes(v[channel])) * W as f32;
                    let dy = half(u16::from_ne_bytes(v[channel + 1])) * H as f32;
                    let error = (dx - extra as f32).hypot(dy);
                    assert!(
                        error <= if extra == 0 { 0.0 } else { 0.05 },
                        "at ({x}, {y}), less_camera={less_camera}, plain_rows={plain_rows:#06x}, flicker={flicker}: residual ({dx}, {dy}), expected ({extra}, 0)"
                    );
                }
            }
        }
    });
}

#[test]
#[ignore = "needs a Vulkan device"]
fn a_predicted_picture_is_the_newest_one_moved_on() {
    on_device(|device| {
        const W: usize = TEST_WIDTH;
        const H: usize = TEST_HEIGHT;
        let size = (W as u32, H as u32);
        // One noise all over, 8 pixels to the right and 4 up with every picture.
        let (noise, _) = test_pictures();
        let picture = |step: usize| -> Vec<u8> {
            (0..H * W)
                .map(|at| {
                    let (x, y) = ((at % W + W - 8 * step) % W, (at / W + 4 * step) % H);
                    // Only the part that is one texture.
                    noise[(y % 80) * W + x]
                })
                .collect()
        };
        let mut gpu = SdlGpu::new(device, Pipelines::new(device).unwrap(), size).unwrap();
        let shape = Shape {
            luma: size,
            chroma: size,
            deep: false,
            paired: false,
        };
        // SAFETY: this thread's textures of the live device.
        unsafe {
            let mut newest = None;
            for step in 0..6 {
                let bytes = picture(step);
                let texture = upload(device, &bytes, size).unwrap();
                gpu.picture(step as u32, texture.1[0], size, false).unwrap();
                newest = Some((bytes, texture));
            }
            let (bytes, texture) = newest.unwrap();
            let planes = [texture.1[0]; 3];
            assert_eq!(phase(Duration::ZERO, Duration::from_millis(16)), 0.0);
            let same = gpu.moved(5, planes, shape, size, 0.0).unwrap().unwrap();
            assert_eq!(
                read(device, same[0], size),
                bytes,
                "phase 0 changes nothing"
            );

            let half = gpu.moved(5, planes, shape, size, 0.5).unwrap().unwrap();
            assert_ne!(half[0], half[1]);
            let (half, next) = (read(device, half[2], size), picture(5));
            // All the movement is camera movement. When a late warp already took it
            // into account, the same search should leave the newest picture in place.
            let residual = gpu.moved(5, planes, shape, size, 2.5).unwrap().unwrap();
            let residual = read(device, residual[2], size);
            let mut wrong = 0;
            let mut doubled = 0;
            for y in 96..H - 96 {
                for x in 96..W - 96 {
                    let expected = next[(y + 2) * W + x - 4];
                    wrong += u32::from(half[y * W + x].abs_diff(expected) > 3);
                    doubled += u32::from(residual[y * W + x].abs_diff(next[y * W + x]) > 3);
                }
            }
            let all = ((H - 192) * (W - 192)) as u32;
            assert!(wrong * 50 < all, "{wrong} of {all} pixels are not moved");
            assert!(doubled * 50 < all, "{doubled} of {all} pixels moved twice");
        }
    });
}

/// Software decoding leaves 10-bit codes in the low bits of 16, PyroWave fills all 16: the search sees the same
/// picture as in 8 bits all the same, and takes the next one for a new one.
#[test]
#[ignore = "needs a Vulkan device"]
fn sixteen_bit_planes_are_searched_like_the_same_picture_in_eight_bits() {
    on_device(|device| {
        let size = (TEST_WIDTH as u32, TEST_HEIGHT as u32);
        let (first, second) = test_pictures();
        for (low, times) in [(true, 4), (false, 257)] {
            let mut gpu = SdlGpu::new(device, Pipelines::new(device).unwrap(), size).unwrap();
            gpu.low = low;
            for (number, bytes) in (0..).zip([&first, &second]) {
                let texels: Vec<u8> = (bytes.iter())
                    .flat_map(|&byte| (u16::from(byte) * times).to_le_bytes())
                    .collect();
                let texture = upload_as(device, PLANES[2], &texels, size).unwrap();
                // SAFETY: this thread's texture of the live device.
                unsafe { gpu.picture(number, texture.1[0], size, false) }.unwrap();
                let seen = read(device, gpu.luma(0), size);
                let wrong = (seen.iter().zip(bytes)).filter(|(a, b)| a.abs_diff(**b) > 1);
                assert_eq!(wrong.count(), 0, "picture {number}, low: {low}");
            }
            // SAFETY: the live device.
            unsafe { SDL_WaitForGPUIdle(device.0) };
            let (of, [differ, moved]) = gpu.compared().expect("compared");
            assert!(of == 1 && nightjar_core::frame_gen::repeats::is_new(differ, moved));
        }
    });
}

/// A game at half the stream's rate: each picture comes twice, the second as the encoder left it. The
/// second is known for what it is, and the next new one's motion is the whole way from the last new one.
#[test]
#[ignore = "needs a Vulkan device"]
fn a_picture_sent_again_is_known_and_the_next_is_searched_from_the_last_new_one() {
    on_device(|device| {
        const W: usize = TEST_WIDTH;
        const H: usize = TEST_HEIGHT;
        let size = (W as u32, H as u32);
        let (noise, _) = test_pictures();
        let mut gpu = SdlGpu::new(device, Pipelines::new(device).unwrap(), size).unwrap();
        let mut seed = 1u32;
        for number in 0..12u32 {
            let step = number as usize / 2;
            let bytes: Vec<u8> = (0..H * W)
                .map(|at| {
                    // Coding noise of up to two codes.
                    seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                    noise[at / W % 80 * W + (at % W + W - 8 * step) % W] + (seed >> 16 & 3) as u8
                })
                .collect();
            let texture = upload(device, &bytes, size).unwrap();
            // SAFETY: this thread's texture of the live device.
            let found = unsafe { gpu.picture(number, texture.1[0], size, false) };
            assert_eq!(found, Ok(number > 0));
            // SAFETY: the live device.
            unsafe { SDL_WaitForGPUIdle(device.0) };
            let Some((of, [differ, moved])) = gpu.compared() else {
                assert_eq!(number, 0);
                continue;
            };
            assert_eq!(of, number);
            assert!(gpu.compared().is_none(), "said once");
            let again = number % 2 == 1;
            let new = nightjar_core::frame_gen::repeats::is_new(differ, moved);
            assert_eq!(new, !again, "{number}: {differ} {moved}");
            if again {
                gpu.again(number).unwrap();
                assert!(gpu.kept.contains(&Some(number - 1)) || number == 1);
            } else {
                // SAFETY: the live device.
                let vectors = unsafe { gpu.found() }.unwrap();
                let columns = W.div_ceil(BLOCK);
                let inside =
                    (6..H / BLOCK - 6).flat_map(|y| (10..columns - 10).map(move |x| (x, y)));
                let (right, all) = inside.fold((0, 0), |(right, all), (x, y)| {
                    let v = vectors[y * columns + x];
                    let is = (v[0] - 8.0).abs() < 1.0 && v[1].abs() < 1.0;
                    (right + u32::from(is), all + 1)
                });
                assert!(right * 10 >= all * 9, "{number}: {right} of {all}");
            }
        }
    });
}

/// The video texture as the presenter uses it: a predicted picture is drawn in place of the
/// decoded one, through the texture as well as straight into the target, and nothing of it stays.
#[test]
#[ignore = "needs a Vulkan device and SDL's offscreen video driver"]
fn the_video_texture_shows_the_predicted_picture_and_then_its_own_again() {
    use crate::media::{FRAME_NV12, FrameInfo, PlanarLayout};
    use crate::stream::present::VideoTexture;
    const W: usize = TEST_WIDTH;
    const H: usize = TEST_HEIGHT;
    let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
    // One noise, 8 pixels to the right with every picture.
    let (noise, _) = test_pictures();
    let luma = |step: usize| -> Vec<u8> {
        (0..H * W)
            .map(|at| noise[at / W % 80 * W + (at % W + W - 8 * step) % W])
            .collect()
    };
    // SAFETY: plain SDL calls on objects made here, on one thread; the picture's planes outlive
    // each upload, which copies them.
    unsafe {
        SDL_SetHint(SDL_HINT_VIDEO_DRIVER, c"offscreen".as_ptr());
        assert!(SDL_Init(SDL_INIT_VIDEO), "{}", crate::sdl::error());
        let window = SDL_CreateWindow(c"predicted".as_ptr(), 64, 64, SDL_WINDOW_HIDDEN);
        let renderer = crate::sdl::create_renderer(window, true);
        assert_eq!(crate::sdl::renderer_name(renderer), "gpu");
        let device = Device(
            crate::sdl::renderer_pointer(renderer, SDL_PROP_RENDERER_GPU_DEVICE_POINTER).cast(),
        );
        let mut video = VideoTexture::default();
        assert!(video.shown_planes().is_none(), "no picture yet");
        let upload = |video: &mut VideoTexture, step: usize| {
            let (mut luma, mut chroma) = (luma(step), vec![128u8; W * H / 2]);
            let info = FrameInfo {
                width: W as i32,
                height: H as i32,
                kind: FRAME_NV12,
                ten_bit: 0,
                pts: 0,
                data: [luma.as_mut_ptr(), chroma.as_mut_ptr(), ptr::null_mut()],
                linesize: [W as i32; 3],
                color_space: 1,
                color_range: 1,
                color_trc: 1,
                centred_chroma: false,
            };
            let layout = PlanarLayout::of_semi_planar(&info).unwrap();
            video.show_own_planes();
            assert!(
                video.upload_planar(renderer, &info, layout, 1.0),
                "{:?}",
                video.failure
            );
        };
        // What SDL draws of the video texture, one float a pixel, or the plane pass itself.
        let drawn = |video: &mut VideoTexture, direct: bool| -> Vec<f32> {
            let target = SDL_CreateTexture(
                renderer,
                SDL_PIXELFORMAT_RGBA64_FLOAT,
                SDL_TEXTUREACCESS_TARGET,
                W as i32,
                H as i32,
            );
            let whole = SDL_FRect {
                x: 0.0,
                y: 0.0,
                w: W as f32,
                h: H as f32,
            };
            if direct {
                assert!(SDL_SetRenderTarget(renderer, target));
                let texture = video.texture;
                assert!(video.draw_direct(renderer, &whole, texture));
            } else {
                let texture = video.sdl_texture(renderer);
                assert!(SDL_SetRenderTarget(renderer, target));
                assert!(SDL_RenderTexture(renderer, texture, ptr::null(), &whole));
            }
            let read = SDL_RenderReadPixels(renderer, ptr::null());
            let pixels = SDL_ConvertSurface(read, SDL_PIXELFORMAT_RGBA128_FLOAT);
            let values = std::slice::from_raw_parts((*pixels).pixels.cast::<f32>(), W * H * 4)
                .iter()
                .copied()
                .step_by(4)
                .collect();
            SDL_DestroySurface(pixels);
            SDL_DestroySurface(read);
            SDL_SetRenderTarget(renderer, ptr::null_mut());
            SDL_DestroyTexture(target);
            values
        };
        let apart = |a: &[f32], b: &[f32]| {
            let inside = (96..H - 96).flat_map(|y| (96..W - 96).map(move |x| y * W + x));
            inside.map(|at| (a[at] - b[at]).abs()).sum::<f32>() / ((H - 192) * (W - 192)) as f32
        };

        let size = (W as u32, H as u32);
        let mut gpu = SdlGpu::new(device, Pipelines::new(device).unwrap(), size).unwrap();
        for step in 0..5 {
            upload(&mut video, step);
            let shown = video.shown_planes().unwrap();
            assert_eq!(shown.visible, size);
            assert_eq!(shown.shape.chroma, (size.0 / 2, size.1 / 2));
            gpu.picture(step as u32, shown.textures[0], shown.visible, false)
                .unwrap();
        }
        // Straight first: the texture's draw is once a picture.
        let own = [true, false].map(|direct| drawn(&mut video, direct));
        let mut moved = |video: &mut VideoTexture, phase: f32| {
            let shown = video.shown_planes().unwrap();
            let planes = gpu
                .moved(4, shown.textures, shown.shape, shown.visible, phase)
                .unwrap()
                .unwrap();
            video.show_moved_planes(planes).unwrap();
            assert!(video.shows_moved());
        };
        moved(&mut video, 0.5);
        let half = [true, false].map(|direct| drawn(&mut video, direct));
        assert!(apart(&half[0], &half[1]) < 0.002, "both ways show the same");
        // Another phase in the same planes is drawn anew.
        moved(&mut video, 1.0);
        let whole = drawn(&mut video, false);
        video.show_own_planes();
        assert!(!video.shows_moved());
        assert_eq!(drawn(&mut video, false), own[1], "its own planes again");
        assert_eq!(drawn(&mut video, false), own[1], "and they stay");

        // The next picture is where the last one's prediction was, and drawn as it came.
        moved(&mut video, 1.0);
        upload(&mut video, 5);
        let next = [true, false].map(|direct| drawn(&mut video, direct));
        assert!(apart(&own[0], &next[0]) > 0.02, "the picture moves");
        assert!(apart(&whole, &next[1]) < apart(&own[1], &next[1]) / 5.0);
        assert!(apart(&half[1], &next[1]) > apart(&whole, &next[1]) * 2.0);

        // One that is never presented, and the generator goes: its draw reads nothing of what came
        // after it in the same memory.
        gpu.picture(5, video.shown_planes().unwrap().textures[0], size, false)
            .unwrap();
        let predict = |gpu: &mut SdlGpu, video: &mut VideoTexture, phase: f32| {
            let shown = video.shown_planes().unwrap();
            let planes = (gpu.moved(5, shown.textures, shown.shape, shown.visible, phase))
                .unwrap()
                .unwrap();
            video.show_moved_planes(planes).unwrap();
        };
        predict(&mut gpu, &mut video, 1.0);
        let presented = drawn(&mut video, true);
        let late = SDL_CreateTexture(
            renderer,
            SDL_PIXELFORMAT_RGBA64_FLOAT,
            SDL_TEXTUREACCESS_TARGET,
            W as i32,
            H as i32,
        );
        assert!(SDL_SetRenderTarget(renderer, late));
        let whole = SDL_FRect {
            x: 0.0,
            y: 0.0,
            w: W as f32,
            h: H as f32,
        };
        let texture = video.texture;
        super::super::linux::draw_now(renderer, || {
            assert!(video.draw_direct(renderer, &whole, texture));
        });
        drop(gpu);
        let shape = video.shown_planes().unwrap().shape;
        let others: Vec<_> = (0..8).map(|_| upload_grey(device, shape)).collect();
        let read = SDL_RenderReadPixels(renderer, ptr::null());
        let pixels = SDL_ConvertSurface(read, SDL_PIXELFORMAT_RGBA128_FLOAT);
        let kept: Vec<f32> = std::slice::from_raw_parts((*pixels).pixels.cast::<f32>(), W * H * 4)
            .iter()
            .copied()
            .step_by(4)
            .collect();
        assert!(apart(&presented, &kept) < 0.002, "it read freed planes");
        SDL_DestroySurface(pixels);
        SDL_DestroySurface(read);
        SDL_SetRenderTarget(renderer, ptr::null_mut());
        SDL_DestroyTexture(late);
        drop(others);

        video.destroy();
        assert!(video.shown_planes().is_none());
        SDL_DestroyRenderer(renderer);
        SDL_DestroyWindow(window);
        SDL_Quit();
    }
}

/// A search of the driver in place of ours: it is shown each picture's luma, answers when it is
/// done, and its vectors move the picture as ours would.
#[test]
#[ignore = "needs a Vulkan device"]
fn a_drivers_search_moves_the_picture_once_it_answers() {
    use crate::stream::frame_gen::engine::tests::stand_in;
    use std::sync::atomic::Ordering;
    on_device(|device| {
        const W: usize = TEST_WIDTH;
        const H: usize = TEST_HEIGHT;
        let size = (W as u32, H as u32);
        // One noise, 8 pixels to the right with every picture.
        let (noise, _) = test_pictures();
        let picture = |step: usize| -> Vec<u8> {
            (0..H * W)
                .map(|at| noise[at / W % 80 * W + (at % W + W - 8 * step) % W])
                .collect()
        };
        let mut gpu = SdlGpu::new(device, Pipelines::new(device).unwrap(), size).unwrap();
        let (driver, engine) = stand_in(device, size, [8.0, 0.0]);
        let shown = driver.luma;
        gpu.driver = Some(driver);
        let shape = Shape {
            luma: size,
            chroma: size,
            deep: false,
            paired: false,
        };
        let textures: Vec<_> = (0..6)
            .map(|step| upload(device, &picture(step), size).unwrap())
            .collect();
        // SAFETY: this thread's textures of the live device.
        unsafe {
            for (step, texture) in textures.iter().enumerate() {
                let number = step as u32;
                assert_eq!(gpu.picture(number, texture.1[0], size, false), Ok(false));
                assert_eq!(read(device, shown, size), picture(step), "its own size");
                assert_eq!(gpu.searching(), step > 0);
                assert_eq!(gpu.poll(), Ok(false), "it still searches");
                engine.ends();
                assert_eq!(gpu.poll(), Ok(step > 0));
                assert_eq!(gpu.poll(), Ok(false), "said once");
            }
            let vectors = gpu.found().unwrap();
            assert!(vectors.iter().all(|v| *v == [8.0, 0.0]), "{vectors:?}");
            let planes = [textures[5].1[0]; 3];
            let half = gpu.moved(5, planes, shape, size, 0.5).unwrap().unwrap();
            let (half, newest) = (read(device, half[0], size), picture(5));
            let mut wrong = 0;
            for y in 96..H - 96 {
                for x in 96..W - 96 {
                    wrong += u32::from(half[y * W + x].abs_diff(newest[y * W + x - 4]) > 3);
                }
            }
            let all = ((H - 192) * (W - 192)) as u32;
            assert!(wrong * 50 < all, "{wrong} of {all} pixels are not moved");

            // Two pictures before it answers: neither of them has a motion, then all is as before.
            let luma = textures[5].1[0];
            assert_eq!(gpu.picture(6, luma, size, false), Ok(false));
            assert!(gpu.searching());
            assert_eq!(gpu.picture(7, luma, size, false), Ok(false));
            assert!(!gpu.searching() && gpu.busy().unwrap());
            engine.ends();
            assert_eq!(gpu.poll(), Ok(false), "a picture that is gone");
            for (number, first) in [(8, true), (9, false)] {
                assert_eq!(gpu.picture(number, luma, size, false), Ok(false));
                engine.ends();
                assert_eq!(gpu.poll(), Ok(!first));
            }

            // The last one is the one before again: the driver compares the next with that one too.
            SDL_WaitForGPUIdle(device.0);
            assert_eq!(gpu.compared().map(|(number, _)| number), Some(9));
            let (pictures, told) = (gpu.pictures, engine.again.load(Ordering::Relaxed));
            gpu.again(9).unwrap();
            gpu.again(9).unwrap();
            assert_eq!(engine.again.load(Ordering::Relaxed), told + 1, "once");
            assert_eq!(gpu.picture(20, luma, size, false), Ok(false));
            assert_eq!(gpu.pictures, pictures, "in the repeat's place");
            engine.ends();
            assert_eq!(gpu.poll(), Ok(true));

            // Ours takes over in the middle of a search.
            gpu.picture(10, luma, size, false).unwrap();
            let waker: Waker = Arc::new(|| {});
            gpu.use_search(Search::Shader, 640, waker.clone()).unwrap();
            assert_eq!(gpu.picture(11, luma, size, false), Ok(false));
            assert_eq!(gpu.picture(12, luma, size, false), Ok(true));
            assert!(
                gpu.use_search(Search::NvidiaOpticalFlow, 640, waker)
                    .is_err()
            );
        }
    });
}

/// A stream that changes its size gets a new search of the driver, whose end wakes the loop too.
#[test]
#[ignore = "needs a Vulkan device"]
fn a_drivers_search_still_wakes_the_loop_after_a_change_of_size() {
    use crate::stream::frame_gen::engine::tests::stand_in;
    use std::sync::atomic::{AtomicU32, Ordering};
    on_device(|device| {
        let (size, other) = ((640, 384), (960, 540));
        let (driver, before) = stand_in(device, size, [1.0, 1.0]);
        let mut gpu = SdlGpu::with_driver(device, size, driver).unwrap();
        let woken = Arc::new(AtomicU32::new(0));
        let count = woken.clone();
        gpu.use_search(
            engine::SEARCH,
            640,
            Arc::new(move || {
                count.fetch_add(1, Ordering::Relaxed);
            }),
        )
        .unwrap();
        before.ends();
        assert_eq!(woken.load(Ordering::Relaxed), 1);

        let mut after = None;
        gpu.resize(other, |device, size| {
            let (driver, hand) = stand_in(device, size, [1.0, 1.0]);
            after = Some(hand);
            Ok(driver)
        })
        .unwrap();
        assert_eq!(gpu.textures.size, other);
        after.unwrap().ends();
        assert_eq!(woken.load(Ordering::Relaxed), 2);
    });
}

/// The test of a driver's search hands over its pictures at once. On a card that still copies for the one
/// before, or readies the search's images, it waits, or the search would leave one out and not be taken.
#[test]
#[ignore = "needs a Vulkan device"]
fn a_drivers_search_is_tried_on_a_card_that_takes_its_time() {
    use crate::stream::frame_gen::engine::tests::slow_stand_in;
    on_device(|device| {
        let (previous, newest) = test_pictures();
        let pictures = [previous, newest].map(|bytes| upload(device, &bytes, TEST_SIZE).unwrap());
        let mut gpu = SdlGpu::new(device, Pipelines::new(device).unwrap(), TEST_SIZE).unwrap();
        let pictures = [pictures[0].1[0], pictures[1].1[0]];
        let slow = Duration::from_millis(5);
        // SAFETY: this thread's textures of the live device.
        let trial = unsafe {
            gpu.try_driver(&pictures, TEST_SIZE, TEST_SIZE, |device, size| {
                Ok(slow_stand_in(device, size, slow))
            })
        }
        .unwrap();
        assert_eq!(trial.search, engine::SEARCH);
        assert!(trial.right > 0.0, "{trial:?}");
        assert!(trial.took >= slow, "a search takes that long: {trial:?}");
        // A search that stays busy is no reason to wait for ever.
        gpu.driver = Some(slow_stand_in(device, TEST_SIZE, STUCK * 4));
        let begun = Instant::now();
        // SAFETY: as above.
        assert!(unsafe { gpu.time_driver(&pictures) }.is_err());
        assert!(begun.elapsed() < STUCK * 2);
        gpu.driver = None;
    });
}
