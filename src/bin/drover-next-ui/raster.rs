//! CPU backend for a small, mostly static utility. No OpenGL context, GPU
//! compiler, animated render loop, or worker pool is needed to show the panel.
use egui::{
    ColorImage, Context, Pos2, Rect, TextureId, TexturesDelta,
    epaint::{ClippedShape, ImageData, Primitive, Vertex},
};
use egui_winit::winit::{
    raw_window_handle::{HasWindowHandle, RawWindowHandle},
    window::Window,
};
use std::collections::HashMap;
use windows_sys::Win32::Graphics::Gdi::{
    BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, GetDC, ReleaseDC, SetDIBitsToDevice,
};

#[derive(Default)]
pub struct Canvas {
    textures: HashMap<TextureId, ColorImage>,
    previous: Vec<ClippedShape>,
    pub pixels: Vec<u32>,
    width: usize,
    height: usize,
    scale: f32,
}

impl Canvas {
    pub fn render(
        &mut self,
        ctx: &Context,
        shapes: Vec<ClippedShape>,
        delta: TexturesDelta,
        scale: f32,
        width: usize,
        height: usize,
    ) {
        if width == 0 || height == 0 {
            return;
        }
        let full = self.width != width
            || self.height != height
            || self.scale != scale
            || !delta.set.is_empty()
            || self.previous.is_empty();
        for (id, update) in delta.set {
            let ImageData::Color(image) = update.image;
            if let Some([x, y]) = update.pos {
                let base = self
                    .textures
                    .get_mut(&id)
                    .expect("texture allocated before patch");
                let stride = base.width();
                for (i, row) in image.pixels.chunks_exact(image.width()).enumerate() {
                    let offset = (y + i) * stride + x;
                    base.pixels[offset..offset + row.len()].copy_from_slice(row);
                }
            } else {
                self.textures
                    .insert(id, std::sync::Arc::unwrap_or_clone(image));
            }
        }
        let screen = Rect::from_min_max(
            Pos2::ZERO,
            egui::pos2(width as f32 / scale, height as f32 / scale),
        );
        let dirty = if full || self.previous.len() != shapes.len() {
            screen
        } else {
            // Moving a pointer or blinking the text caret usually changes just
            // one field. Redraw underlying layers only within those bounds.
            self.previous
                .iter()
                .zip(&shapes)
                .filter(|(a, b)| a != b)
                .flat_map(|(a, b)| [a, b])
                .fold(Rect::NOTHING, |area, s| {
                    area.union(s.shape.visual_bounding_rect().intersect(s.clip_rect))
                })
                .expand(2.0)
                .intersect(screen)
        };
        self.width = width;
        self.height = height;
        self.scale = scale;
        self.pixels.resize(width * height, 0);
        if dirty.is_positive() {
            let paint = shapes
                .iter()
                .filter(|shape| shape.shape.visual_bounding_rect().intersects(dirty))
                .cloned()
                .collect();
            for batch in ctx.tessellate(paint, scale) {
                let Primitive::Mesh(mesh) = batch.primitive else {
                    continue;
                };
                let Some(texture) = self.textures.get(&mesh.texture_id) else {
                    continue;
                };
                let clip = batch.clip_rect.intersect(dirty);
                if !clip.is_positive() {
                    continue;
                }
                let clip = Bounds {
                    x0: (clip.left() * scale).round() as usize,
                    x1: width.min((clip.right() * scale).round() as usize),
                    y0: (clip.top() * scale).round() as usize,
                    y1: height.min((clip.bottom() * scale).round() as usize),
                };
                for indices in mesh.indices.as_chunks::<3>().0 {
                    let vertices = std::array::from_fn(|i| mesh.vertices[indices[i] as usize]);
                    triangle(&mut self.pixels, width, texture, clip, vertices, scale);
                }
            }
        }
        self.previous = shapes;
        for id in delta.free {
            self.textures.remove(&id);
        }
    }

    pub fn present(&self, window: &Window) {
        let Ok(handle) = window.window_handle() else {
            return;
        };
        let RawWindowHandle::Win32(win) = handle.as_raw() else {
            return;
        };
        let hwnd = win.hwnd.get() as *mut _;
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: self.width as i32,
                biHeight: -(self.height as i32),
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        // Top-down 32-bit DIB with one BGRX DWORD per pixel; no stride padding.
        unsafe {
            let dc = GetDC(hwnd);
            if !dc.is_null() {
                SetDIBitsToDevice(
                    dc,
                    0,
                    0,
                    self.width as u32,
                    self.height as u32,
                    0,
                    0,
                    0,
                    self.height as u32,
                    self.pixels.as_ptr().cast(),
                    &info,
                    DIB_RGB_COLORS,
                );
                ReleaseDC(hwnd, dc);
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Bounds {
    x0: usize,
    x1: usize,
    y0: usize,
    y1: usize,
}

#[derive(Clone, Copy)]
struct Point {
    x: f32,
    y: f32,
    color: [f32; 4],
    u: f32,
    v: f32,
}
impl Point {
    fn mix(self, b: Self, f: f32) -> Self {
        let lerp = |a: f32, b: f32| a + (b - a) * f;
        Self {
            x: lerp(self.x, b.x),
            y: lerp(self.y, b.y),
            color: std::array::from_fn(|i| lerp(self.color[i], b.color[i])),
            u: lerp(self.u, b.u),
            v: lerp(self.v, b.v),
        }
    }
}

fn triangle(
    pixels: &mut [u32],
    width: usize,
    tex: &ColorImage,
    clip: Bounds,
    vertices: [Vertex; 3],
    scale: f32,
) {
    let [mut a, mut b, mut c] = vertices.map(|v| Point {
        x: v.pos.x * scale,
        y: v.pos.y * scale,
        color: v.color.to_array().map(f32::from),
        u: v.uv.x * tex.width() as f32,
        v: v.uv.y * tex.height() as f32,
    });
    if a.y > b.y {
        std::mem::swap(&mut a, &mut b);
    }
    if b.y > c.y {
        std::mem::swap(&mut b, &mut c);
    }
    if a.y > b.y {
        std::mem::swap(&mut a, &mut b);
    }
    let textured = vertices.iter().any(|v| v.uv != Pos2::ZERO);
    let solid = !textured
        && vertices[0].color.is_opaque()
        && vertices[0].color == vertices[1].color
        && vertices[0].color == vertices[2].color;
    // Pixel centers with half-open top/left coverage. Both adjacent triangles
    // evaluate their common edge in the same direction.
    let begin = |n: f32| (n - 0.5).ceil() as usize;
    for y in begin(a.y).max(clip.y0)..begin(c.y).min(clip.y1) {
        let center = y as f32 + 0.5;
        let edge = |p: Point, q: Point| p.mix(q, (center - p.y) / (q.y - p.y));
        let mut l = edge(a, c);
        let mut r = if center < b.y { edge(a, b) } else { edge(b, c) };
        if l.x > r.x {
            std::mem::swap(&mut l, &mut r);
        }
        let start = begin(l.x).max(clip.x0);
        let stop = begin(r.x).min(clip.x1);
        if start >= stop {
            continue;
        }
        let line = &mut pixels[y * width + start..y * width + stop];
        if solid {
            let [red, g, blue, _] = vertices[0].color.to_array();
            line.fill(u32::from_le_bytes([blue, g, red, 255]));
            continue;
        }
        let dx = 1.0 / (r.x - l.x);
        for (i, pixel) in line.iter_mut().enumerate() {
            let p = l.mix(r, (start as f32 + i as f32 + 0.5 - l.x) * dx);
            let mut color = p.color;
            if textured {
                let x = (p.u as usize).min(tex.width() - 1);
                let y = (p.v as usize).min(tex.height() - 1);
                let sample = tex.pixels[y * tex.width() + x].to_array();
                for (channel, value) in color.iter_mut().zip(sample) {
                    *channel *= value as f32 / 255.0;
                }
            }
            let [blue, g, red, _] = pixel.to_le_bytes();
            let factor = 1.0 - color[3] / 255.0;
            let over = |src: f32, dst: u8| (src + factor * dst as f32 + 0.5) as u8;
            *pixel = u32::from_le_bytes([
                over(color[2], blue),
                over(color[1], g),
                over(color[0], red),
                255,
            ]);
        }
    }
}
