//! GPU image comparison. Pan, zoom, split and difference are all done in the shader.
use crate::pixels::Preview;
use eframe::{
    egui::{
        self, Align, Align2, Area, Color32, CursorIcon, FontId, Id, Key, Label, Layout, Order,
        PointerButton, Pos2, Rect, RichText, Sense, Slider, UiBuilder, Vec2, pos2, vec2,
    },
    egui_wgpu::{self, RenderState, wgpu},
};

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    // The numbers are what the shader expects.
    Split = 0,
    /// Only while holding Space.
    Left = 1,
    Difference = 3,
}

pub struct Viewer {
    rs: RenderState,
    /// Size of the original's texture, which may be shrunk to fit the GPU.
    size: Option<Vec2>,
    /// True pixel sizes: original, left side, right side.
    full: Vec2,
    sides: [Vec2; 2],
    /// The part of the image each side's texture covers, as fractions (x0, y0, x1, y1).
    /// Outside it, that side shows the original.
    regions: [[f32; 4]; 2],
    /// The part of the image on screen, as fractions, after the last frame.
    visible: Option<[f32; 4]>,
    pub mode: Mode,
    pub gain: f32,
    /// Split into top and bottom instead of left and right.
    vertical: bool,
    /// Position of the split line, as a fraction of the view.
    split: f32,
    dragging_split: bool,
    pub show_line: bool,
    /// Time of the last left click, for double-click detection that ignores other buttons.
    last_click: f64,
    fit: bool,
    /// Points per texture pixel of the original.
    scale: f32,
    offset: Vec2,
    /// The eyedropper is active: a click picks a point instead of panning.
    pub picking: bool,
    /// Where the eyedropper clicked, as fractions of the image.
    pick: Option<[f32; 2]>,
}

struct Gpu {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    params: wgpu::Buffer,
    original: Option<wgpu::TextureView>,
    a: Option<wgpu::TextureView>,
    b: Option<wgpu::TextureView>,
    bind: Option<wgpu::BindGroup>,
}

const PARAM_COUNT: usize = 24;
const WHOLE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

/// An encoded result for one side: its pixels, its true size, and the part of the image
/// it covers when only a region was encoded.
pub type Shown<'a> = (&'a Preview, u32, u32, Option<[f32; 4]>);

impl Viewer {
    pub fn new(rs: RenderState) -> Self {
        let gpu = Gpu::new(&rs.device, rs.target_format);
        rs.renderer.write().callback_resources.insert(gpu);
        Self {
            rs,
            size: None,
            full: Vec2::splat(1.0),
            sides: [Vec2::splat(1.0); 2],
            regions: [WHOLE; 2],
            visible: None,
            mode: Mode::Split,
            gain: 8.0,
            vertical: false,
            split: 0.5,
            dragging_split: false,
            show_line: true,
            last_click: f64::NEG_INFINITY,
            fit: true,
            scale: 1.0,
            offset: Vec2::ZERO,
            picking: false,
            pick: None,
        }
    }

    pub fn texture_limit(rs: &RenderState) -> u32 {
        rs.device.limits().max_texture_dimension_2d
    }

    /// Shows a new image on both sides until results arrive. `width`, `height`: true size.
    pub fn set_original(&mut self, p: &Preview, width: u32, height: u32) {
        let view = self.upload(p);
        self.size = Some(vec2(p.width as f32, p.height as f32));
        self.full = vec2(width as f32, height as f32);
        self.sides = [self.full; 2];
        self.regions = [WHOLE; 2];
        self.visible = None;
        self.fit = true;
        self.bind(|g| {
            g.a = Some(view.clone());
            g.b = Some(view.clone());
            g.original = Some(view);
        });
    }

    /// A result with its true pixel size; None shows the original on that side.
    pub fn set_left(&mut self, result: Option<Shown>) {
        self.set_side(0, result);
    }

    pub fn set_right(&mut self, result: Option<Shown>) {
        self.set_side(1, result);
    }

    fn set_side(&mut self, side: usize, result: Option<Shown>) {
        self.sides[side] = result.map_or(self.full, |(_, w, h, _)| vec2(w as f32, h as f32));
        self.regions[side] = result.and_then(|r| r.3).unwrap_or(WHOLE);
        let view = result.map(|(p, _, _, _)| self.upload(p));
        self.bind(|g| {
            let view = view.or_else(|| g.original.clone());
            if side == 0 {
                g.a = view;
            } else {
                g.b = view;
            }
        });
    }

    /// Where the eyedropper clicked, once, as fractions of the image.
    pub fn take_pick(&mut self) -> Option<[f32; 2]> {
        self.pick.take()
    }

    /// The part of the image on screen, as fractions (x0, y0, x1, y1).
    pub fn visible(&self) -> Option<[f32; 4]> {
        self.visible
    }

    /// Back to the empty "drop an image" state.
    pub fn clear(&mut self) {
        self.size = None;
        self.visible = None;
        self.bind(|g| {
            g.a = None;
            g.b = None;
            g.original = None;
            g.bind = None;
        });
    }

    /// Screen pixels per pixel of an image this wide.
    fn zoom_of(&self, width: f32, ppp: f32) -> f32 {
        let size = self.size.map_or(1.0, |s| s.x);
        self.scale * ppp * size / width.max(1.0)
    }

    /// Zoom so that one pixel of an image this wide is one screen pixel.
    fn one_to_one(&mut self, width: f32, rect: Rect, ppp: f32) {
        let size = self.size.map_or(1.0, |s| s.x);
        let target = width / (ppp * size);
        self.zoom_at(rect.center(), rect, target / self.scale, ppp);
    }

    fn upload(&self, p: &Preview) -> wgpu::TextureView {
        let size = wgpu::Extent3d {
            width: p.width,
            height: p.height,
            depth_or_array_layers: 1,
        };
        let texture = self.rs.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("image"),
            size,
            mip_level_count: 1 + p.mips.len() as u32,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let levels = std::iter::once((p.width, p.height, &p.rgba))
            .chain(p.mips.iter().map(|(w, h, d)| (*w, *h, d)));
        for (level, (width, height, data)) in levels.enumerate() {
            self.rs.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: level as u32,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                data,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width * 4),
                    rows_per_image: Some(height),
                },
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
        }
        texture.create_view(&wgpu::TextureViewDescriptor::default())
    }

    fn bind(&self, change: impl FnOnce(&mut Gpu)) {
        let mut renderer = self.rs.renderer.write();
        let Some(g) = renderer.callback_resources.get_mut::<Gpu>() else {
            return;
        };
        change(g);
        let (Some(a), Some(b), Some(o)) = (&g.a, &g.b, &g.original) else {
            return;
        };
        let entry = |binding, resource| wgpu::BindGroupEntry { binding, resource };
        let bind = self
            .rs
            .device
            .create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("compare"),
                layout: &g.layout,
                entries: &[
                    entry(0, g.params.as_entire_binding()),
                    entry(1, wgpu::BindingResource::TextureView(a)),
                    entry(2, wgpu::BindingResource::TextureView(b)),
                    entry(3, wgpu::BindingResource::Sampler(&g.sampler)),
                    entry(4, wgpu::BindingResource::TextureView(o)),
                ],
            });
        g.bind = Some(bind);
    }

    /// Returns true when the left label was clicked.
    pub fn show(&mut self, ui: &mut egui::Ui, left: &str, right: &str) -> bool {
        let (rect, resp) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        let Some(size) = self.size else {
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                "Drop an image here",
                FontId::proportional(22.0),
                ui.visuals().weak_text_color(),
            );
            return false;
        };
        let ppp = ui.ctx().pixels_per_point();

        // egui counts a right click followed by a left click as a double click,
        // so left clicks are timed here.
        if resp.clicked_by(PointerButton::Primary) {
            let now = ui.input(|i| i.time);
            if now - self.last_click < 0.35 {
                self.fit = true;
                self.last_click = f64::NEG_INFINITY;
            } else {
                self.last_click = now;
            }
        }
        if let Some(mouse) = resp.hover_pos() {
            let factor = ui.input(|i| i.zoom_delta() * (i.smooth_scroll_delta().y * 0.004).exp());
            if factor != 1.0 {
                self.zoom_at(mouse, rect, factor, ppp);
            }
        }
        if self.fit {
            // Never enlarge beyond 1:1 of the original.
            let s = (rect.width() / size.x).min(rect.height() / size.y);
            self.scale = s.min(self.full.x / (ppp * size.x));
            self.offset = (rect.size() - size * self.scale) * 0.5;
        }
        // The split line stays on the visible part of the image, so it cannot get lost.
        let axis = usize::from(self.vertical);
        let image = Rect::from_min_size(rect.min + self.offset, size * self.scale).intersect(rect);
        let whole = size * self.scale;
        self.visible = Some([
            ((-self.offset.x) / whole.x).clamp(0.0, 1.0),
            ((-self.offset.y) / whole.y).clamp(0.0, 1.0),
            ((rect.width() - self.offset.x) / whole.x).clamp(0.0, 1.0),
            ((rect.height() - self.offset.y) / whole.y).clamp(0.0, 1.0),
        ]);
        let lo = image.min[axis] + 2.0;
        let hi = (image.max[axis] - 2.0).max(lo);
        let split_at = (rect.min[axis] + self.split * rect.size()[axis]).clamp(lo, hi);
        let split_mode = self.mode == Mode::Split;
        let near = |p: Pos2| split_mode && (p[axis] - split_at).abs() < 10.0;
        // Right button: the line jumps to the pointer and follows it.
        let jump = ui.input(|i| i.pointer.button_down(PointerButton::Secondary));
        if jump && let Some(p) = resp.hover_pos() {
            self.mode = Mode::Split;
            let at = p[axis].clamp(lo, hi);
            self.split = (at - rect.min[axis]) / rect.size()[axis];
        }
        if resp.drag_started_by(PointerButton::Primary) {
            self.dragging_split = ui.input(|i| i.pointer.press_origin()).is_some_and(near);
        }
        if resp.dragged_by(PointerButton::Primary) {
            if self.dragging_split {
                if let Some(p) = resp.interact_pointer_pos() {
                    let at = p[axis].clamp(lo, hi);
                    self.split = (at - rect.min[axis]) / rect.size()[axis];
                }
            } else {
                self.offset += resp.drag_delta();
                self.fit = false;
            }
        }
        // Middle button: always moves the image, even over the line.
        if resp.dragged_by(PointerButton::Middle) {
            self.offset += resp.drag_delta();
            self.fit = false;
        }
        if self.picking {
            let whole = size * self.scale;
            let at = |p: Pos2| (p - rect.min - self.offset) / whole;
            let inside = |p: Pos2| image.contains(p);
            if resp.hover_pos().is_some_and(inside) {
                ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
            }
            if resp.clicked_by(PointerButton::Primary)
                && let Some(p) = resp.interact_pointer_pos().filter(|p| inside(*p))
            {
                let f = at(p);
                self.pick = Some([f.x.clamp(0.0, 1.0), f.y.clamp(0.0, 1.0)]);
            }
        } else if resp.hover_pos().is_some_and(near) {
            let icon = if self.vertical {
                CursorIcon::ResizeVertical
            } else {
                CursorIcon::ResizeHorizontal
            };
            ui.ctx().set_cursor_icon(icon);
        }

        let typing = ui.ctx().memory(|m| m.focused().is_some());
        let peek = !typing && ui.input(|i| i.key_down(Key::Space));
        let mode = if peek { Mode::Left } else { self.mode };
        let params: [f32; PARAM_COUNT] = [
            rect.width(),
            rect.height(),
            self.offset.x,
            self.offset.y,
            size.x,
            size.y,
            self.scale,
            split_at - rect.min[axis],
            mode as u32 as f32,
            self.gain,
            ppp,
            axis as f32,
            if self.show_line { 1.0 } else { 0.0 },
            0.0,
            0.0,
            0.0,
            self.regions[0][0],
            self.regions[0][1],
            self.regions[0][2],
            self.regions[0][3],
            self.regions[1][0],
            self.regions[1][1],
            self.regions[1][2],
            self.regions[1][3],
        ];
        ui.painter().add(egui_wgpu::Callback::new_paint_callback(
            rect,
            Draw { params },
        ));

        // Labels: the left one is a button that opens that side's settings.
        // With a top/bottom split the right side is the bottom one, so its label moves down.
        let half = rect.width() / 2.0 - 12.0;
        let top = rect.top() + 8.0;
        let left_rect = Rect::from_min_size(pos2(rect.left() + 8.0, top), vec2(half, 30.0));
        let right_top = if self.vertical {
            rect.bottom() - 84.0
        } else {
            top
        };
        let right_rect =
            Rect::from_min_size(pos2(rect.right() - 8.0 - half, right_top), vec2(half, 30.0));
        let mut l = ui.new_child(
            UiBuilder::new()
                .max_rect(left_rect)
                .layout(Layout::left_to_right(Align::Min)),
        );
        let clicked = l
            .button(left)
            .on_hover_text("Settings for the left side")
            .clicked();
        let mut r = ui.new_child(
            UiBuilder::new()
                .max_rect(right_rect)
                .layout(Layout::right_to_left(Align::Min)),
        );
        let text = RichText::new(right)
            .color(Color32::WHITE)
            .background_color(Color32::from_black_alpha(160));
        r.add(Label::new(text).selectable(false));

        self.corner_zoom(ui, rect, ppp);
        self.bottom_bar(ui, rect);
        clicked
    }

    /// Each side's zoom in its bottom corner; clicking one shows that side at 1:1.
    fn corner_zoom(&mut self, ui: &mut egui::Ui, rect: Rect, ppp: f32) {
        let size = vec2(110.0, 28.0);
        let y = rect.bottom() - 8.0 - size.y;
        let corners = [
            (
                0,
                pos2(rect.left() + 8.0, y),
                Layout::left_to_right(Align::Max),
            ),
            (
                1,
                pos2(rect.right() - 8.0 - size.x, y),
                Layout::right_to_left(Align::Max),
            ),
        ];
        for (side, at, layout) in corners {
            let width = self.sides[side].x;
            let zoom = self.zoom_of(width, ppp) * 100.0;
            let mut child = ui.new_child(
                UiBuilder::new()
                    .max_rect(Rect::from_min_size(at, size))
                    .layout(layout),
            );
            let text = RichText::new(format!("{zoom:.0}%")).color(Color32::WHITE);
            let button = egui::Button::new(text).fill(Color32::from_black_alpha(170));
            let which = if side == 0 { "Left" } else { "Right" };
            let hover = format!("{which} side's zoom. Click for 100%.");
            if child.add(button).on_hover_text(hover).clicked() {
                self.one_to_one(width, rect, ppp);
            }
        }
    }

    /// Compare mode and split settings, centred over the bottom of the image.
    fn bottom_bar(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let shade = egui::Frame::new()
            .fill(Color32::from_black_alpha(190))
            .inner_margin(4.0);
        Area::new(Id::unique("viewer_bar"))
            .order(Order::Foreground)
            .pivot(Align2::CENTER_BOTTOM)
            .fixed_pos(pos2(rect.center().x, rect.bottom() - 8.0))
            .constrain_to(rect)
            .show(ui.ctx(), |ui| {
                shade.show(ui, |ui| {
                    ui.horizontal(|ui| self.bar_contents(ui));
                });
            });
    }

    fn bar_contents(&mut self, ui: &mut egui::Ui) {
        let hint = "Drag the line, or hold the right button to move it anywhere. The middle button moves the image. \
                    Hold Space to see only the left side. Double-click to fit.";
        ui.selectable_value(&mut self.mode, Mode::Split, "Split")
            .on_hover_text(hint);
        ui.selectable_value(&mut self.mode, Mode::Difference, "Difference");
        if self.mode == Mode::Difference {
            let gain = Slider::new(&mut self.gain, 1.0..=64.0).logarithmic(true);
            ui.add(gain.text("gain"));
        } else {
            ui.separator();
            let arrow = if self.vertical { "↕" } else { "↔" };
            let flip = ui
                .button(arrow)
                .on_hover_text("Split left/right or top/bottom");
            if flip.clicked() {
                self.vertical = !self.vertical;
            }
            let line = ui.selectable_label(self.show_line, "Line");
            if line.on_hover_text("Show or hide the split line").clicked() {
                self.show_line = !self.show_line;
            }
        }
    }

    fn zoom_at(&mut self, mouse: Pos2, rect: Rect, factor: f32, ppp: f32) {
        self.fit = false;
        let m = mouse - rect.min;
        let new = (self.scale * factor).clamp(0.005, 64.0 / ppp);
        self.offset = m - (m - self.offset) * (new / self.scale);
        self.scale = new;
    }
}

struct Draw {
    params: [f32; PARAM_COUNT],
}

impl egui_wgpu::CallbackTrait for Draw {
    fn prepare(
        &self,
        _device: &wgpu::Device,
        queue: &wgpu::Queue,
        _screen: &egui_wgpu::ScreenDescriptor,
        _encoder: &mut wgpu::CommandEncoder,
        resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        if let Some(g) = resources.get::<Gpu>() {
            let bytes: Vec<u8> = self.params.iter().flat_map(|v| v.to_ne_bytes()).collect();
            queue.write_buffer(&g.params, 0, &bytes);
        }
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        resources: &egui_wgpu::CallbackResources,
    ) {
        let Some(g) = resources.get::<Gpu>() else {
            return;
        };
        let Some(bind) = &g.bind else {
            return;
        };
        pass.set_pipeline(&g.pipeline);
        pass.set_bind_group(0, bind, &[]);
        pass.draw(0..3, 0..1);
    }
}

impl Gpu {
    fn new(device: &wgpu::Device, target: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("compare"),
            source: wgpu::ShaderSource::Wgsl(include_str!("compare.wgsl").into()),
        });
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty,
            count: None,
        };
        let uniform = wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let texture = wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        };
        let filtering = wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering);
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("compare"),
            entries: &[
                entry(0, uniform),
                entry(1, texture),
                entry(2, texture),
                entry(3, filtering),
                entry(4, texture),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("compare"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("compare"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(target.into())],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("compare"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("compare"),
            size: (PARAM_COUNT * 4) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            pipeline,
            layout,
            sampler,
            params,
            original: None,
            a: None,
            b: None,
            bind: None,
        }
    }
}
