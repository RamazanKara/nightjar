//! SDL3 mesh and texture stage (`SdlStage`) and tessellated egui painting for [`Gui`].

use std::collections::HashMap;
use std::time::Duration;

use egui::{Rect, TextureId};
use sdl3_sys::everything::*;

use super::{Gui, premultiplied_blend};
use crate::live_glass::{Chain, LIVE_BACKDROP, Stage};

impl Gui {
    /// A stream can run without another egui paint for hours. Release GPU textures
    /// whose last handle was dropped without waiting for that paint's free list.
    #[cfg(target_os = "tvos")]
    pub(crate) fn release_unused_textures(&mut self) {
        let manager = self.ctx.tex_manager();
        let unused: Vec<_> = {
            let manager = manager.read();
            self.textures
                .keys()
                .copied()
                .filter(|id| matches!(id, TextureId::Managed(_)) && manager.meta(*id).is_none())
                .collect()
        };
        for id in unused {
            self.free_texture(id);
        }
    }

    fn free_texture(&mut self, id: TextureId) {
        if let Some(texture) = self.textures.remove(&id) {
            // SAFETY: a texture we created on the live renderer.
            unsafe { SDL_DestroyTexture(texture) };
        }
    }

    pub(super) fn paint_tessellated(
        &mut self,
        renderer: *mut SDL_Renderer,
        mut output: egui::FullOutput,
        primitives: &[egui::ClippedPrimitive],
        repaint: bool,
    ) {
        let textures_changed = !output.textures_delta.set.is_empty();
        for (id, deltas) in output.textures_delta.set.drain() {
            for delta in deltas {
                self.set_texture(renderer, id, &delta);
            }
        }
        let ppp = output.pixels_per_point;
        let mut stage = SdlStage {
            renderer,
            ppp,
            textures: &self.textures,
            scratch: &mut self.mesh_scratch,
            overlay: repaint.then_some(&mut self.overlay.geometry),
            chain: &mut self.chain,
            no_output_said: &mut self.no_output_said,
            window_state: self.window_state,
        };
        self.glass.paint(&mut stage, primitives, textures_changed);
        self.glass.settle(&mut stage);
        if self.glass.take_changed() {
            // Laid out for the old tier; one more pass lands on the new one, then idle again.
            self.repaint_delay = Duration::ZERO;
        }
        // SAFETY: a live renderer.
        unsafe { SDL_SetRenderClipRect(renderer, std::ptr::null()) };
        for id in output.textures_delta.free.drain() {
            self.free_texture(id);
        }
    }

    fn set_texture(
        &mut self,
        renderer: *mut SDL_Renderer,
        id: TextureId,
        delta: &egui::epaint::ImageDelta,
    ) {
        let egui::ImageData::Color(image) = &delta.image;
        let [w, h] = image.size;
        // SAFETY: SDL calls on a live renderer with a buffer of w*h RGBA pixels.
        unsafe {
            let texture = match (delta.pos, self.textures.get(&id)) {
                (Some(_), Some(&texture)) => texture,
                (Some(_), None) => {
                    // Full texture creation failed earlier; wait for the next whole upload instead of
                    // allocating a patch-sized texture at origin.
                    return;
                }
                (None, _) => {
                    if let Some(old) = self.textures.remove(&id) {
                        SDL_DestroyTexture(old);
                    }
                    let texture = SDL_CreateTexture(
                        renderer,
                        SDL_PIXELFORMAT_RGBA32,
                        SDL_TEXTUREACCESS_STATIC,
                        w as i32,
                        h as i32,
                    );
                    if texture.is_null() {
                        eprintln!(
                            "nightjar: SDL_CreateTexture failed for {id:?} ({w}x{h}): {}",
                            crate::sdl::error()
                        );
                        return;
                    }
                    SDL_SetTextureBlendMode(texture, premultiplied_blend());
                    let mode = if delta.options.magnification == egui::TextureFilter::Nearest {
                        SDL_SCALEMODE_NEAREST
                    } else {
                        SDL_SCALEMODE_LINEAR
                    };
                    SDL_SetTextureScaleMode(texture, mode);
                    self.textures.insert(id, texture);
                    texture
                }
            };
            let [x, y] = delta.pos.unwrap_or([0, 0]);
            let rect = SDL_Rect {
                x: x as i32,
                y: y as i32,
                w: w as i32,
                h: h as i32,
            };
            if !SDL_UpdateTexture(texture, &rect, image.pixels.as_ptr().cast(), (w * 4) as i32) {
                eprintln!(
                    "nightjar: SDL_UpdateTexture failed for {:?}: {}",
                    id,
                    crate::sdl::error()
                );
            }
        }
    }
}

#[derive(Default)]
pub(super) struct MeshGeometry {
    xy: Vec<f32>,
    colors: Vec<SDL_FColor>,
}

impl MeshGeometry {
    fn project(&mut self, mesh: &egui::epaint::Mesh, ppp: f32) {
        self.xy.clear();
        self.colors.clear();
        self.xy.reserve(mesh.vertices.len() * 2);
        self.colors.reserve(mesh.vertices.len());
        for v in &mesh.vertices {
            self.xy.push(v.pos.x * ppp);
            self.xy.push(v.pos.y * ppp);
            let [r, g, b, a] = v.color.to_array();
            self.colors.push(SDL_FColor {
                r: f32::from(r) / 255.0,
                g: f32::from(g) / 255.0,
                b: f32::from(b) / 255.0,
                a: f32::from(a) / 255.0,
            });
        }
    }
}

// These keys identify immutable meshes in one OverlayShown. They are never
// dereferenced. Replacing the primitives or scale also replaces the map.
// Lazy population avoids building a cache for live menus and animations.
#[derive(Default)]
pub(super) struct OverlayGeometry(HashMap<*const egui::epaint::Mesh, MeshGeometry>);

impl OverlayGeometry {
    fn geometry(&mut self, mesh: &egui::epaint::Mesh, ppp: f32) -> &MeshGeometry {
        self.0.entry(std::ptr::from_ref(mesh)).or_insert_with(|| {
            let mut geometry = MeshGeometry::default();
            geometry.project(mesh, ppp);
            geometry
        })
    }
}

/// A frame's meshes on the renderer that shows the video.
struct SdlStage<'a> {
    renderer: *mut SDL_Renderer,
    ppp: f32,
    textures: &'a HashMap<TextureId, *mut SDL_Texture>,
    scratch: &'a mut MeshGeometry,
    overlay: Option<&'a mut OverlayGeometry>,
    chain: &'a mut Chain,
    no_output_said: &'a mut bool,
    window_state: *mut SDL_GPURenderState,
}

impl Stage for SdlStage<'_> {
    fn size(&self) -> (i32, i32) {
        let (mut w, mut h) = (0, 0);
        // SAFETY: a live renderer and two live integers.
        unsafe { SDL_GetCurrentRenderOutputSize(self.renderer, &mut w, &mut h) };
        (w, h)
    }

    fn mesh(&mut self, clip: Rect, mesh: &egui::epaint::Mesh) {
        let ppp = self.ppp;
        let texture = match self.textures.get(&mesh.texture_id) {
            Some(&texture) => texture,
            None if mesh.texture_id == LIVE_BACKDROP => {
                let Some(output) = self.chain.output() else {
                    if !std::mem::replace(self.no_output_said, true) {
                        eprintln!(
                            "nightjar: glass sampled the live backdrop with no chain output: a surface without a boundary, or a chain that failed"
                        );
                    }
                    return;
                };
                output
            }
            None => return,
        };
        if mesh.indices.is_empty() {
            return;
        }
        let rect = SDL_Rect {
            x: (clip.min.x * ppp).round() as i32,
            y: (clip.min.y * ppp).round() as i32,
            w: ((clip.max.x - clip.min.x) * ppp).round() as i32,
            h: ((clip.max.y - clip.min.y) * ppp).round() as i32,
        };
        if rect.w <= 0 || rect.h <= 0 {
            return;
        }
        let geometry = if let Some(cache) = &mut self.overlay {
            cache.geometry(mesh, ppp)
        } else {
            self.scratch.project(mesh, ppp);
            &*self.scratch
        };
        let stride = std::mem::size_of::<egui::epaint::Vertex>() as i32;
        let uv = &mesh.vertices[0].uv.x as *const f32;
        // SAFETY: the arrays hold `vertices.len()` entries; uv points into the vertex
        // array with the vertex stride; indices are u32.
        unsafe {
            // Glass's own targets keep SDL's draw; only the window's target takes the state.
            let state = if SDL_GetRenderTarget(self.renderer).is_null() {
                self.window_state
            } else {
                std::ptr::null_mut()
            };
            if !state.is_null() {
                SDL_SetGPURenderState(self.renderer, state);
            }
            SDL_SetRenderClipRect(self.renderer, &rect);
            SDL_RenderGeometryRaw(
                self.renderer,
                texture,
                geometry.xy.as_ptr(),
                8,
                geometry.colors.as_ptr(),
                std::mem::size_of::<SDL_FColor>() as i32,
                uv,
                stride,
                mesh.vertices.len() as i32,
                mesh.indices.as_ptr().cast(),
                mesh.indices.len() as i32,
                4,
            );
            if !state.is_null() {
                SDL_SetGPURenderState(self.renderer, std::ptr::null_mut());
            }
        }
    }

    fn targets_work(&mut self) -> Result<(), String> {
        Chain::check(self.renderer)
    }

    fn begin_scene(&mut self) -> Result<(), String> {
        self.chain.begin(self.renderer)
    }

    fn end_scene(&mut self, timed: bool) -> Result<Option<f32>, String> {
        self.chain.run(self.renderer, timed)
    }

    fn release(&mut self) {
        self.chain.release();
    }

    fn driver(&self) -> String {
        nightjar_desktop_media::sdl::renderer_driver(self.renderer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_repaint_reuses_only_the_current_mesh_and_scale() {
        let mut mesh = egui::epaint::Mesh::default();
        mesh.vertices.push(egui::epaint::Vertex {
            pos: egui::pos2(1.5, -2.0),
            uv: egui::pos2(0.0, 0.0),
            color: egui::Color32::from_rgba_premultiplied(32, 64, 96, 128),
        });
        let mut other = mesh.clone();
        other.vertices[0].pos.x = 9.0;
        let mut cache = OverlayGeometry::default();
        let geometry = cache.geometry(&mesh, 2.0);
        let first = geometry.xy.as_ptr();
        assert_eq!(geometry.xy, [3.0, -4.0]);
        assert_eq!(geometry.colors[0].g, 64.0 / 255.0);
        assert_eq!(geometry.colors[0].a, 128.0 / 255.0);
        assert_eq!(cache.geometry(&other, 2.0).xy, [18.0, -4.0]);
        assert_eq!(cache.geometry(&mesh, 2.0).xy.as_ptr(), first);
        let mut replacement = OverlayGeometry::default();
        assert_eq!(replacement.geometry(&mesh, 1.0).xy, [1.5, -2.0]);
    }
}
