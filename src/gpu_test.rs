//! Which graphics API (Vulkan, DX12, OpenGL) runs the viewer fastest on this computer.
//! Each is started and given work like the viewer's; the fastest is used from the next start.
use eframe::egui_wgpu::wgpu;
use std::time::{Duration, Instant};

/// The result for one graphics API.
#[derive(Clone)]
pub struct Measured {
    pub backend: wgpu::Backend,
    /// Graphics card name, or why this API could not be used.
    pub detail: String,
    /// Time to start the API and the card. None when it failed.
    pub start: Option<Duration>,
    /// Time per frame of the test work.
    pub frame: Option<Duration>,
}

/// Started as `schrink.exe --gpu-test <api>`: tests one API and prints the result.
pub const CHILD_FLAG: &str = "--gpu-test";

const APIS: [(wgpu::Backends, wgpu::Backend, &str); 3] = [
    (wgpu::Backends::VULKAN, wgpu::Backend::Vulkan, "vulkan"),
    (wgpu::Backends::DX12, wgpu::Backend::Dx12, "dx12"),
    (wgpu::Backends::GL, wgpu::Backend::Gl, "gl"),
];

/// Tests every API, each in its own short-lived copy of Schrink: a graphics driver that
/// crashes (some Intel Vulkan drivers do) then only ends that copy, and that API is
/// reported as crashed. Takes a few seconds; run it off the UI thread.
pub fn run() -> Vec<Measured> {
    let exe = std::env::current_exe();
    APIS.iter()
        .map(|&(_, backend, name)| {
            let result = match &exe {
                Ok(exe) => run_copy(exe, name),
                Err(e) => Err(e.to_string()),
            };
            match result {
                Ok((detail, start, frame)) => Measured {
                    backend,
                    detail,
                    start: Some(start),
                    frame: Some(frame),
                },
                Err(e) => Measured {
                    backend,
                    detail: e,
                    start: None,
                    frame: None,
                },
            }
        })
        .collect()
}

fn run_copy(exe: &std::path::Path, name: &str) -> Result<(String, Duration, Duration), String> {
    use std::{
        io::Read,
        process::{Command, Stdio},
    };
    let mut copy = Command::new(exe)
        .args([CHILD_FLAG, name])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let started = Instant::now();
    let status = loop {
        match copy.try_wait().map_err(|e| e.to_string())? {
            Some(status) => break status,
            None if started.elapsed() > Duration::from_secs(30) => {
                let _ = copy.kill();
                return Err("did not finish".into());
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    let mut out = String::new();
    if let Some(mut stdout) = copy.stdout.take() {
        let _ = stdout.read_to_string(&mut out);
    }
    let fields: Vec<&str> = out.trim().splitn(4, '\t').collect();
    match fields.as_slice() {
        ["ok", start, frame, detail] => {
            let start = Duration::from_micros(start.parse().unwrap_or(0));
            let frame = Duration::from_nanos(frame.parse().unwrap_or(0));
            Ok((detail.to_string(), start, frame))
        }
        ["fail", reason, ..] => Err(reason.to_string()),
        _ if !status.success() => Err("crashed in the graphics driver".into()),
        _ => Err("no result".into()),
    }
}

/// In the copy: tests one API and prints "ok, start µs, frame ns, card" or "fail, reason".
pub fn child(name: &str) {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetErrorMode(mode: u32) -> u32;
    }
    // A crash here must not open Windows' "stopped working" box: the parent notices it.
    const NO_ERROR_BOXES: u32 = 0x0001 | 0x0002 | 0x8000;
    // SAFETY: only changes how this process reports errors.
    unsafe { SetErrorMode(NO_ERROR_BOXES) };
    let Some(&(backends, ..)) = APIS.iter().find(|a| a.2 == name) else {
        return;
    };
    // SCHRINK_CRASH_TEST=gpu-vulkan (or -dx12, -gl) fakes a driver crash, for testing.
    if std::env::var("SCHRINK_CRASH_TEST").is_ok_and(|v| v == format!("gpu-{name}")) {
        // SAFETY: deliberately not safe: writes to address 0 to crash this copy.
        unsafe { std::ptr::null_mut::<u8>().write_volatile(1) };
    }
    let line = match measure(backends) {
        Ok((detail, start, frame)) => {
            format!("ok\t{}\t{}\t{detail}", start.as_micros(), frame.as_nanos())
        }
        Err(e) => format!("fail\t{}", e.replace(['\t', '\n'], " ")),
    };
    println!("{line}");
}

/// The fastest working API. Frame time decides; when several are within 15%, Vulkan or
/// DX12 before OpenGL (the least dependable on Windows), then the one that starts sooner.
pub fn best(results: &[Measured]) -> Option<wgpu::Backend> {
    let working: Vec<_> = results.iter().filter(|m| m.frame.is_some()).collect();
    let fastest = working.iter().filter_map(|m| m.frame).min()?;
    working
        .iter()
        .filter(|m| {
            m.frame
                .is_some_and(|f| f.as_secs_f64() <= fastest.as_secs_f64() * 1.15)
        })
        .min_by_key(|m| (m.backend == wgpu::Backend::Gl, m.start))
        .map(|m| m.backend)
}

const SHADER: &str = "
@group(0) @binding(0) var t: texture_2d<f32>;
@group(0) @binding(1) var s: sampler;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    var c = vec4<f32>(0.0);
    for (var i = 0; i < 16; i++) {
        let o = vec2<f32>(f32(i % 4), f32(i / 4)) * 1.7;
        c += textureSampleLevel(t, s, (p.xy * 1.9 + o) / 4096.0, 0.0);
    }
    return c / 16.0;
}
";

const FRAMES: u32 = 30;

fn measure(backends: wgpu::Backends) -> Result<(String, Duration, Duration), String> {
    let started = Instant::now();
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = backends;
    let instance = wgpu::Instance::new(desc);
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: None,
        ..Default::default()
    }))
    .map_err(|_| "not available".to_owned())?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))
        .map_err(|e| e.to_string())?;
    let start = started.elapsed();
    let name = adapter.get_info().name;

    // A 4096 x 4096 image read 16 times per pixel into a 1920 x 1080 frame: about what
    // the viewer does with a large photo.
    let size = 4096;
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test image"),
        size: wgpu::Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let pixels: Vec<u8> = (0..size * size * 4).map(|i| (i * 7 % 251) as u8).collect();
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(size * 4),
            rows_per_image: Some(size),
        },
        wgpu::Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: 1,
        },
    );
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test frame"),
        size: wgpu::Extent3d {
            width: 1920,
            height: 1080,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let target_view = target.create_view(&Default::default());
    let view = texture.create_view(&Default::default());
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty,
        count: None,
    };
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &[
            entry(
                0,
                wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
            ),
            entry(
                1,
                wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            ),
        ],
    });
    let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(&sampler),
            },
        ],
    });
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(SHADER.into()),
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: None,
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs"),
            buffers: &[],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs"),
            targets: &[Some(wgpu::TextureFormat::Rgba8Unorm.into())],
            compilation_options: Default::default(),
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    });

    let frame = |count: u32| -> Result<Duration, String> {
        let started = Instant::now();
        for _ in 0..count {
            let mut encoder = device.create_command_encoder(&Default::default());
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: None,
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &target_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&pipeline);
                pass.set_bind_group(0, &bind, &[]);
                pass.draw(0..3, 0..1);
            }
            queue.submit([encoder.finish()]);
            device
                .poll(wgpu::PollType::wait_indefinitely())
                .map_err(|e| e.to_string())?;
        }
        Ok(started.elapsed() / count.max(1))
    };
    // The first frames include one-time setup, such as uploading the image.
    frame(3)?;
    let per_frame = frame(FRAMES)?;
    Ok((name, start, per_frame))
}

#[cfg(test)]
mod tests {
    #[test]
    fn graphics_apis() {
        for m in super::run() {
            println!(
                "{:?}: {} start {:?} frame {:?}",
                m.backend, m.detail, m.start, m.frame
            );
        }
    }
}
