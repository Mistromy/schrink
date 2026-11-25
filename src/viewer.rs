//! GPU image comparison. Pan, zoom, split and difference are all done in the shader.
use crate::pixels::Preview;
use eframe::{
    egui::{self, Align2, Color32, CursorIcon, FontId, Key, Pos2, Rect, Sense, Vec2, pos2, vec2},
    egui_wgpu::{self, RenderState, wgpu},
};

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Split,
    Original,
    Result,
    Difference,
}

pub struct Viewer {
    rs: RenderState,
    size: Option<Vec2>,
    has_result: bool,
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
            has_result: false,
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

    pub fn set_original(&mut self, p: &Preview) {
        let view = self.upload(p);
        self.size = Some(vec2(p.width as f32, p.height as f32));
        self.has_result = false;
        self.fit = true;
        self.bind(|g| {
            g.b = Some(view.clone()); // until the first result arrives
            g.a = Some(view);
        });
    }

    pub fn set_result(&mut self, p: &Preview) {
        let view = self.upload(p);
        self.has_result = true;
        self.bind(|g| g.b = Some(view));
    }

    /// Back to showing only the original.
    pub fn clear_result(&mut self) {
        self.has_result = false;
    }

    /// Screen pixels per image pixel.
    pub fn zoom(&self, ppp: f32) -> f32 {
        self.scale * ppp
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

    pub fn show(&mut self, ui: &mut egui::Ui) {
        let (rect, resp) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        let Some(size) = self.size else {
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                "Drop an image here",
                FontId::proportional(22.0),
                ui.visuals().weak_text_color(),
            );
            return;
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
        let split_mode = self.mode == Mode::Split && self.has_result;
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
        let mode = if peek || !self.has_result {
            Mode::Original
        } else {
            self.mode
        };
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

        if mode == Mode::Split {
            let font = FontId::proportional(13.0);
            let y = rect.top() + 8.0;
            let left = pos2(rect.left() + 8.0, y);
            let right = pos2(rect.right() - 8.0, y);
            let p = ui.painter();
            p.text(
                left,
                Align2::LEFT_TOP,
                "Original",
                font.clone(),
                Color32::WHITE,
            );
            p.text(right, Align2::RIGHT_TOP, "Result", font, Color32::WHITE);
        }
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
            a: None,
            b: None,
            bind: None,
        }
    }
}
