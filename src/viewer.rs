//! GPU image comparison. Pan, zoom, split and difference are all done in the shader.
use crate::pixels::Preview;
use eframe::{
    egui::{
        self, Align, Align2, Color32, CursorIcon, FontId, Key, Label, Layout, Pos2, Rect, RichText,
        Sense, Slider, UiBuilder, Vec2, pos2, vec2,
    },
    egui_wgpu::{self, RenderState, wgpu},
};

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Split,
    Left,
    Right,
    Difference,
}

pub struct Viewer {
    rs: RenderState,
    size: Option<Vec2>,
    pub mode: Mode,
    pub gain: f32,
    split: f32,
    dragging_split: bool,
    fit: bool,
    scale: f32,
    offset: Vec2,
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

const PARAM_COUNT: usize = 12;

impl Viewer {
    pub fn new(rs: RenderState) -> Self {
        let gpu = Gpu::new(&rs.device, rs.target_format);
        rs.renderer.write().callback_resources.insert(gpu);
        Self {
            rs,
            size: None,
            mode: Mode::Split,
            gain: 8.0,
            split: 0.5,
            dragging_split: false,
            fit: true,
            scale: 1.0,
            offset: Vec2::ZERO,
        }
    }

    pub fn texture_limit(rs: &RenderState) -> u32 {
        rs.device.limits().max_texture_dimension_2d
    }

    /// Shows a new image on both sides until results arrive.
    pub fn set_original(&mut self, p: &Preview) {
        let view = self.upload(p);
        self.size = Some(vec2(p.width as f32, p.height as f32));
        self.fit = true;
        self.bind(|g| {
            g.a = Some(view.clone());
            g.b = Some(view.clone());
            g.original = Some(view);
        });
    }

    /// None shows the original on that side.
    pub fn set_left(&mut self, p: Option<&Preview>) {
        let view = p.map(|p| self.upload(p));
        self.bind(|g| g.a = view.or_else(|| g.original.clone()));
    }

    pub fn set_right(&mut self, p: Option<&Preview>) {
        let view = p.map(|p| self.upload(p));
        self.bind(|g| g.b = view.or_else(|| g.original.clone()));
    }

    pub fn fit(&mut self) {
        self.fit = true;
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
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        self.rs.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &p.rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(p.width * 4),
                rows_per_image: Some(p.height),
            },
            size,
        );
        texture.create_view(&wgpu::TextureViewDescriptor::default())
    }

    fn bind(&self, change: impl FnOnce(&mut Gpu)) {
        let mut renderer = self.rs.renderer.write();
        let Some(g) = renderer.callback_resources.get_mut::<Gpu>() else {
            return;
        };
        change(g);
        let (Some(a), Some(b)) = (&g.a, &g.b) else {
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

        if resp.double_clicked() {
            self.fit = true;
        }
        if let Some(mouse) = resp.hover_pos() {
            let factor = ui.input(|i| i.zoom_delta() * (i.smooth_scroll_delta().y * 0.004).exp());
            if factor != 1.0 {
                self.zoom_at(mouse, rect, factor, ppp);
            }
        }

        // Dragging near the line moves it, anywhere else pans.
        let split_x = rect.left() + self.split * rect.width();
        let split_mode = self.mode == Mode::Split;
        let near = |p: Pos2| split_mode && (p.x - split_x).abs() < 10.0;
        if resp.drag_started() {
            self.dragging_split = ui.input(|i| i.pointer.press_origin()).is_some_and(near);
        }
        if resp.dragged() {
            if self.dragging_split {
                if let Some(p) = resp.interact_pointer_pos() {
                    self.split = ((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
                }
            } else {
                self.offset += resp.drag_delta();
                self.fit = false;
            }
        }
        if resp.hover_pos().is_some_and(near) {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
        }

        if self.fit {
            // Never enlarge beyond 1:1.
            let s = (rect.width() / size.x).min(rect.height() / size.y);
            self.scale = s.min(1.0 / ppp);
            self.offset = (rect.size() - size * self.scale) * 0.5;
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
            self.split * rect.width(),
            mode as u32 as f32,
            self.gain,
            ppp,
            0.0,
        ];
        ui.painter().add(egui_wgpu::Callback::new_paint_callback(
            rect,
            Draw { params },
        ));

        // Labels: the left one is a button that opens that side's settings.
        let top = rect.top() + 8.0;
        let half = rect.width() / 2.0 - 12.0;
        let left_rect = Rect::from_min_size(pos2(rect.left() + 8.0, top), vec2(half, 30.0));
        let right_rect =
            Rect::from_min_size(pos2(rect.right() - 8.0 - half, top), vec2(half, 30.0));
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

        self.bottom_bar(ui, rect, ppp);
        clicked
    }

    /// Compare mode, difference gain and zoom, drawn over the bottom of the image.
    fn bottom_bar(&mut self, ui: &mut egui::Ui, rect: Rect, ppp: f32) {
        let shade = egui::Frame::new()
            .fill(Color32::from_black_alpha(170))
            .inner_margin(4.0);
        let bar = Rect::from_min_max(
            pos2(rect.left() + 8.0, rect.bottom() - 40.0),
            pos2(rect.right() - 8.0, rect.bottom() - 8.0),
        );
        let mut left = ui.new_child(
            UiBuilder::new()
                .max_rect(bar)
                .layout(Layout::left_to_right(Align::Max)),
        );
        shade.show(&mut left, |ui| {
            ui.horizontal(|ui| {
                let m = &mut self.mode;
                ui.selectable_value(m, Mode::Split, "Split");
                ui.selectable_value(m, Mode::Left, "Left")
                    .on_hover_text("Hold Space to see the left side");
                ui.selectable_value(m, Mode::Right, "Right");
                ui.selectable_value(m, Mode::Difference, "Difference");
                if self.mode == Mode::Difference {
                    let gain = Slider::new(&mut self.gain, 1.0..=64.0).logarithmic(true);
                    ui.add(gain.text("gain"));
                }
            });
        });
        let mut right = ui.new_child(
            UiBuilder::new()
                .max_rect(bar)
                .layout(Layout::right_to_left(Align::Max)),
        );
        shade.show(&mut right, |ui| {
            let zoom = format!("{:.0}%", self.scale * ppp * 100.0);
            ui.add(Label::new(RichText::new(zoom).color(Color32::WHITE)).selectable(false))
                .on_hover_text("Scroll to zoom, double-click to fit");
        });
    }

    fn zoom_at(&mut self, mouse: Pos2, rect: Rect, factor: f32, ppp: f32) {
        self.fit = false;
        let m = mouse - rect.min;
        let new = (self.scale * factor).clamp(0.01, 64.0 / ppp);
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
