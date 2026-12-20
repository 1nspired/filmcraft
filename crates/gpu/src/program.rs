//! Metal Program monitor. Keep the export compositor and its shader independent.
//! Map pixel centres on the CPU in f64, then evaluate the same four source taps
//! and premultiplied normal blend in f32 on the GPU.
use super::{FramePlan, GpuCompositor, OUTPUT_FORMAT, PixelData, PlanLayer, PreparedPlan, accum_pass, tex_entry};
use filmcraft_color::{linear_to_srgb_u8_table, normalize_c, normalize_y, to_linear};
use filmcraft_geom::Affine;
use filmcraft_render::plan::{LayerFx, effect_image_with};
use wgpu::util::DeviceExt;

type Target = Option<(wgpu::Texture, wgpu::TextureView, (u32, u32))>;

pub(super) struct Program {
    layout: wgpu::BindGroupLayout,
    intermediate: wgpu::RenderPipeline,
    display: wgpu::RenderPipeline,
    scratch: [Target; 2],
}

impl Program {
    fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("program"),
            source: wgpu::ShaderSource::Wgsl(include_str!("program.wgsl").into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("program"),
            entries: &[
                tex_entry(0),
                tex_entry(1),
                tex_entry(2),
                tex_entry(3),
                tex_entry(4),
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let pl =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("program"), bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
        let pipeline = |name, format| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(name),
                layout: Some(&pl),
                vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(name),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        Self {
            intermediate: pipeline("intermediate", wgpu::TextureFormat::Rgba32Float),
            display: pipeline("display", OUTPUT_FORMAT),
            layout,
            scratch: [None, None],
        }
    }
}

struct Source {
    planes: [wgpu::TextureView; 4],
    matrix: Affine,
    bits: u32,
    shift: (u32, u32),
    alpha: bool,
    code_scale: f32,
}

impl Source {
    fn parameters(&self, l: &PlanLayer, w: u32, h: u32, back: bool) -> Option<Vec<f32>> {
        let info = l.frame.color;
        let (kr, kb) = info.matrix.kr_kb();
        let (sx, sy) = self.shift;
        let n = if self.bits == 0 { 0 } else { 1u32 << self.bits };
        let inv = self.matrix.inverse()?;
        let x0 = 8192 + 3 * n;
        // Header of Params followed by transfer, code and inverse raster tables.
        let header = [
            kr.to_bits(),
            kb.to_bits(),
            self.code_scale.to_bits(),
            l.opacity.to_bits(),
            sx,
            sy,
            u32::from(self.alpha),
            u32::from(back),
            8192,
            8192 + n,
            8192 + 2 * n,
            x0,
            x0 + w,
            u32::from(n == 0),
            0,
            0,
        ];
        let mut data = Vec::with_capacity((16 + x0 + w + h) as usize);
        data.extend(header.map(f32::from_bits));
        data.extend((0..4096).map(|i| to_linear(i as f32 / 4095., info.transfer)));
        data.extend(linear_to_srgb_u8_table().iter().map(|&v| f32::from(v) / 255.));
        data.extend((0..n).map(|i| normalize_y(i, self.bits, info.range)));
        data.extend((0..n).map(|i| normalize_c(i, self.bits, info.range)));
        data.extend((0..n).map(|i| i as f32 / (n - 1) as f32));
        let wgpu::Extent3d { width, height, .. } = self.planes[0].texture().size();
        let b = self.matrix.bounds(&filmcraft_geom::Rect::new(0., 0., width as f64, height as f64));
        let axis = |p: u32, a: f64, t: f64, lo: f64, hi: f64| {
            let p = f64::from(p);
            if p < lo.floor() || p >= hi.ceil() { -2. } else { (a * (p + 0.5) + t) as f32 }
        };
        data.extend((0..w).map(|x| axis(x, inv.a, inv.e, b.x, b.right())));
        data.extend((0..h).map(|y| axis(y, inv.d, inv.f, b.y, b.bottom())));
        Some(data)
    }
}

#[derive(Clone, Debug)]
pub(super) struct LinearSource {
    image: filmcraft_render::Image,
    matrix: Affine,
}

impl LinearSource {
    pub(super) fn bytes(&self) -> usize {
        self.image.px.len() * size_of::<f32>()
    }

    // Managed sources require colour conversion before interpolation. Do it
    // on the frame worker, including the reference prefilter for reductions.
    fn prepare(l: &PlanLayer, raw16: bool) -> Option<Self> {
        let mut matrix = l.matrix;
        let native = match l.frame.data {
            PixelData::Yuv8 { .. } => true,
            PixelData::Yuv16 { bits, .. } => raw16 || bits <= 11,
            _ => false,
        };
        if native && l.input.is_none() && matrix.a.abs().min(matrix.d.abs()) > 0.5 {
            return None;
        }
        let fx = LayerFx { size: (l.frame.width, l.frame.height), decimation: 1, turns: 0, ops: Vec::new() };
        let mut image = effect_image_with(&l.frame, &fx, l.input.as_deref());
        while matrix.a.abs().min(matrix.d.abs()) <= 0.5 && image.w >= 4 && image.h >= 4 {
            image = image.downsample2();
            matrix = matrix.then_apply(&Affine::scale(2., 2.));
        }
        Some(Self { image, matrix })
    }
}

/// Prepare the Metal Program viewer on a frame worker. Never used by export.
/// Keep the standard compositor for effect graphs and nonseparable transforms.
pub fn prepare_metal_program(plan: &FramePlan, raw16: bool) -> PreparedPlan {
    if let FramePlan::Layers { layers, .. } = plan
        && !layers.is_empty()
        && layers.iter().all(|l| {
            l.matrix.b == 0.
                && l.matrix.c == 0.
                && l.matrix.inverse().is_some()
                && l.fx.is_none()
                && l.blend == super::Blend::Normal
                && !(l.frame.width == 1 && l.frame.height == 1)
        })
    {
        let program: Vec<_> = layers.iter().map(|l| LinearSource::prepare(l, raw16)).collect();
        let layers = layers.iter().zip(&program).map(|(l, linear)| if linear.is_none() && !raw16 { super::prepare_frame(&l.frame) } else { None }).collect();
        return PreparedPlan { program, layers, ..Default::default() };
    }
    super::prepare_with(plan, raw16)
}

impl GpuCompositor {
    fn program_source(&mut self, l: &PlanLayer, prepared: &PreparedPlan, i: usize) -> Option<Source> {
        if let Some(src) = prepared.program.get(i)?.as_ref() {
            let img = &src.image;
            let v = self.plane_texture(img.w as u32, img.h as u32, wgpu::TextureFormat::Rgba32Float, bytemuck::cast_slice(&img.px), 16);
            return Some(Source {
                planes: [v, self.dummy.clone(), self.dummy.clone(), self.dummy.clone()],
                matrix: src.matrix,
                bits: 0,
                shift: (0, 0),
                alpha: false,
                code_scale: 1.,
            });
        }
        let (bits, shift) = match &l.frame.data {
            PixelData::Yuv8 { chroma, .. } => (8, chroma.shifts()),
            PixelData::Yuv16 { bits, chroma, .. } => (*bits, chroma.shifts()),
            _ => return None,
        };
        let key = self.upload(&l.frame, prepared.layers.get(i)?.as_ref());
        let up = self.uploads.get(&key)?;
        Some(Source { planes: up.views.clone(), matrix: l.matrix, bits, shift, alpha: up.alpha_scale != 0., code_scale: up.code_scale })
    }
    /// Present a Program frame on Metal. Other compositing plans retain their
    /// existing GPU path. This entry point is never used by export.
    pub fn program_prepared(&mut self, plan: &FramePlan, prep: &PreparedPlan) -> (wgpu::TextureView, (u32, u32)) {
        self.program_layers(plan, prep).unwrap_or_else(|| self.composite_prepared(plan, Some(prep)))
    }

    fn program_layers(&mut self, plan: &FramePlan, prep: &PreparedPlan) -> Option<(wgpu::TextureView, (u32, u32))> {
        let FramePlan::Layers { width, height, layers } = plan else { return None };
        if prep.program.is_empty() {
            return None;
        }
        let (w, h) = (*width as u32, *height as u32);
        let out = Self::target(&self.device, &mut self.output, w, h, OUTPUT_FORMAT, wgpu::TextureUsages::COPY_SRC);
        let mut enc = self.device.create_command_encoder(&Default::default());
        let mut below = self.dummy.clone();
        for (i, l) in layers.iter().enumerate() {
            let src = self.program_source(l, prep, i)?;
            let data = src.parameters(l, w, h, i > 0)?;
            let program = self.program.get_or_insert_with(|| Program::new(&self.device));
            let params = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("Program tables"),
                contents: bytemuck::cast_slice(&data),
                usage: wgpu::BufferUsages::STORAGE,
            });
            let view = |binding, v| wgpu::BindGroupEntry { binding, resource: wgpu::BindingResource::TextureView(v) };
            let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("program"),
                layout: &program.layout,
                entries: &[
                    view(0, &src.planes[0]),
                    view(1, &src.planes[1]),
                    view(2, &src.planes[2]),
                    view(3, &src.planes[3]),
                    view(4, &below),
                    wgpu::BindGroupEntry { binding: 5, resource: params.as_entire_binding() },
                ],
            });
            let (dest, pipeline) = if i + 1 == layers.len() {
                (out.clone(), &program.display)
            } else {
                (
                    Self::target(&self.device, &mut program.scratch[i % 2], w, h, wgpu::TextureFormat::Rgba32Float, wgpu::TextureUsages::empty()),
                    &program.intermediate,
                )
            };
            {
                let mut pass = accum_pass(&mut enc, &dest, wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT));
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, &bg, &[]);
                pass.draw(0..3, 0..1);
            }
            below = dest;
        }
        self.queue.submit([enc.finish()]);
        self.evict_uploads();
        Some((out, (w, h)))
    }
}
