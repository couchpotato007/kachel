//! The GPU path (ADR 0060): wgpu draws the rectangles and borders as instanced signed-distance quads into an offscreen
//! texture, glyphon draws the text with the same `FontSystem` as the CPU path. Commands are drawn in paint order: the
//! rectangles between two lines of text form one draw call, each run of text its own text renderer.

use glyphon::cosmic_text::{Buffer, Metrics, Shaping, Wrap};
use glyphon::{
    Cache, Color, ColorMode, FontSystem, Resolution, SwashCache, TextArea, TextAtlas, TextBounds, TextRenderer,
    Viewport,
};
use wgpu::util::DeviceExt;

use crate::paint::{attrs, line_height, Command, DrawList, MIN_TEXT_SIZE};
use crate::Frame;

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// One rectangle or border in device pixels, as the vertex data of the quad pipeline. `params` is the outer radius, the
/// radius of the hole, whether there is a hole (1.0 for a border with an inner area) and an unused value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Quad {
    pub(crate) rect: [f32; 4],
    pub(crate) inner: [f32; 4],
    pub(crate) params: [f32; 4],
    pub(crate) color: [f32; 4],
}

/// One line of text in device pixels: its text, its top left corner, its font size and line height, its weight and colour.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TextRun {
    pub(crate) text: String,
    pub(crate) left: f32,
    pub(crate) top: f32,
    pub(crate) size: f32,
    pub(crate) line: f32,
    pub(crate) weight: i64,
    pub(crate) color: [u8; 4],
}

/// A step of the GPU path, in paint order: the quads of consecutive rectangles, or the text of consecutive lines.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Step {
    Quads(Vec<Quad>),
    Text(Vec<TextRun>),
}

/// The geometry of a list: the steps in paint order, in device pixels (the same rounding as the CPU path: a radius is
/// clamped to half the smaller side first, a border's hole has the radius less the widest side).
pub(crate) fn plan(list: &DrawList) -> Vec<Step> {
    let s = list.scale;
    let mut steps: Vec<Step> = Vec::new();
    for command in &list.commands {
        match command {
            Command::Rect { rect: [x, y, w, h], radius, color } => {
                let r = radius.clamp(0.0, (w.min(*h) / 2.0).max(0.0));
                let quad = Quad {
                    rect: [x * s, y * s, w * s, h * s],
                    inner: [0.0; 4],
                    params: [r * s, 0.0, 0.0, 0.0],
                    color: unit(*color),
                };
                quads(&mut steps).push(quad);
            }
            Command::Border { rect: [x, y, w, h], radius, widths, color } => {
                let [top, right, bottom, left] = *widths;
                let r = radius.clamp(0.0, (w.min(*h) / 2.0).max(0.0));
                let (iw, ih) = (w - left - right, h - top - bottom);
                let (inner, inner_r, has_hole) = if iw > 0.0 && ih > 0.0 {
                    let widest = widths.iter().copied().fold(0.0_f32, f32::max);
                    let inner_r = (r - widest).clamp(0.0, (iw.min(ih) / 2.0).max(0.0));
                    ([(x + left) * s, (y + top) * s, iw * s, ih * s], inner_r * s, 1.0)
                } else {
                    ([0.0; 4], 0.0, 0.0)
                };
                let quad = Quad {
                    rect: [x * s, y * s, w * s, h * s],
                    inner,
                    params: [r * s, inner_r, has_hole, 0.0],
                    color: unit(*color),
                };
                quads(&mut steps).push(quad);
            }
            Command::Text { text, x, y, size, weight, color } => {
                let size = size.max(MIN_TEXT_SIZE);
                let run = TextRun {
                    text: text.clone(),
                    left: x * s,
                    top: y * s,
                    size: size * s,
                    line: line_height(size) * s,
                    weight: *weight,
                    color: *color,
                };
                texts(&mut steps).push(run);
            }
        }
    }
    steps
}

fn unit(c: [u8; 4]) -> [f32; 4] {
    c.map(|v| f32::from(v) / 255.0)
}

fn quads(steps: &mut Vec<Step>) -> &mut Vec<Quad> {
    if !matches!(steps.last(), Some(Step::Quads(_))) {
        steps.push(Step::Quads(Vec::new()));
    }
    match steps.last_mut() {
        Some(Step::Quads(quads)) => quads,
        _ => unreachable!("the last step is quads"),
    }
}

fn texts(steps: &mut Vec<Step>) -> &mut Vec<TextRun> {
    if !matches!(steps.last(), Some(Step::Text(_))) {
        steps.push(Step::Text(Vec::new()));
    }
    match steps.last_mut() {
        Some(Step::Text(runs)) => runs,
        _ => unreachable!("the last step is text"),
    }
}

/// The vertex bytes of quads: each quad is its four vectors, one after the other, as native-endian f32.
fn quad_bytes(quads: &[Quad]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(quads.len() * 64);
    for quad in quads {
        for vector in [quad.rect, quad.inner, quad.params, quad.color] {
            for v in vector {
                bytes.extend_from_slice(&v.to_ne_bytes());
            }
        }
    }
    bytes
}

/// A GPU that draws `DrawList`s: the Vulkan adapter, the quad pipeline and the glyphon atlas. Created once and reused.
pub struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    quad_layout: wgpu::BindGroupLayout,
    viewport: Viewport,
    atlas: TextAtlas,
    /// One text renderer per run of text in a list: each is prepared once per frame, its buffer is written at submission.
    text: Vec<TextRenderer>,
    swash: SwashCache,
}

impl Gpu {
    /// The Vulkan adapter, its device and the pipelines. Err with the reason when no adapter or device can be created.
    pub fn new() -> Result<Gpu, String> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::VULKAN,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::default(),
            force_fallback_adapter: false,
            apply_limit_buckets: false,
            compatible_surface: None,
        }))
        .map_err(|e| e.to_string())?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
            .map_err(|e| e.to_string())?;

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("quad"),
            source: wgpu::ShaderSource::Wgsl(include_str!("gpu/quad.wgsl").into()),
        });
        let quad_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("globals"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("quad"),
            bind_group_layouts: &[Some(&quad_layout)],
            immediate_size: 0,
        });
        let attributes = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4];
        let vertex_layout = wgpu::VertexBufferLayout {
            array_stride: 64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &attributes,
        };
        let premultiplied = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("quad"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[Some(vertex_layout)],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: FORMAT,
                    blend: Some(wgpu::BlendState { color: premultiplied, alpha: premultiplied }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let cache = Cache::new(&device);
        let viewport = Viewport::new(&device, &cache);
        // The target is Rgba8Unorm holding sRGB values (tiny-skia blends in sRGB), so glyphs must not be linearized.
        let atlas = TextAtlas::with_color_mode(&device, &queue, &cache, FORMAT, ColorMode::Web);
        Ok(Gpu { device, queue, pipeline, quad_layout, viewport, atlas, text: Vec::new(), swash: SwashCache::new() })
    }

    /// Draws `list` into an offscreen texture and reads it back as premultiplied RGBA8.
    pub fn render(&mut self, list: &DrawList, fs: &mut FontSystem) -> Frame {
        let (w, h) = (list.width, list.height);
        let steps = plan(list);
        self.viewport.update(&self.queue, Resolution { width: w, height: h });
        let bounds = TextBounds { left: 0, top: 0, right: w as i32, bottom: h as i32 };

        // Shape the text of every run, then prepare each run with its own text renderer.
        let mut shaped: Vec<Vec<Buffer>> = Vec::new();
        for step in &steps {
            if let Step::Text(runs) = step {
                let mut buffers = Vec::with_capacity(runs.len());
                for run in runs {
                    buffers.push(shape(fs, run));
                }
                shaped.push(buffers);
            }
        }
        let mut run_index = 0;
        for step in &steps {
            let Step::Text(runs) = step else {
                continue;
            };
            if self.text.len() <= run_index {
                self.text.push(TextRenderer::new(
                    &mut self.atlas,
                    &self.device,
                    wgpu::MultisampleState::default(),
                    None,
                ));
            }
            let areas: Vec<TextArea> = runs
                .iter()
                .zip(&shaped[run_index])
                .map(|(run, buffer)| {
                    let [r, g, b, a] = run.color;
                    TextArea {
                        buffer,
                        left: run.left,
                        top: run.top - baseline_shift(buffer),
                        scale: 1.0,
                        bounds,
                        default_color: Color::rgba(r, g, b, a),
                        custom_glyphs: &[],
                    }
                })
                .collect();
            self.text[run_index]
                .prepare(&self.device, &self.queue, fs, &mut self.atlas, &self.viewport, areas, &mut self.swash)
                .expect("the text of a frame fits the atlas");
            run_index += 1;
        }

        let target = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("target"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let globals = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("globals"),
            contents: &quad_bytes_of_vector([w as f32, h as f32, 0.0, 0.0]),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("globals"),
            layout: &self.quad_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: globals.as_entire_binding() }],
        });

        let [r, g, b, a] = list.background.map(|v| f64::from(v) / 255.0);
        let clear = wgpu::Color { r: r * a, g: g * a, b: b * a, a };
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("frame") });
        let mut buffers = Vec::new();
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("frame"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(clear), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let mut run_index = 0;
            for step in &steps {
                match step {
                    Step::Quads(quads) => {
                        let instances = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                            label: Some("quads"),
                            contents: &quad_bytes(quads),
                            usage: wgpu::BufferUsages::VERTEX,
                        });
                        pass.set_pipeline(&self.pipeline);
                        pass.set_bind_group(0, &bind, &[]);
                        pass.set_vertex_buffer(0, instances.slice(..));
                        pass.draw(0..6, 0..quads.len() as u32);
                        buffers.push(instances);
                    }
                    Step::Text(_) => {
                        self.text[run_index]
                            .render(&self.atlas, &self.viewport, &mut pass)
                            .expect("the text of a frame renders");
                        run_index += 1;
                    }
                }
            }
        }

        let row = (w * 4).div_ceil(256) * 256;
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: u64::from(row) * u64::from(h),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &target,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(h) },
            },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        self.queue.submit(Some(encoder.finish()));
        let slice = readback.slice(..);
        slice.map_async(wgpu::MapMode::Read, |result| result.expect("the readback maps"));
        self.device.poll(wgpu::PollType::wait_indefinitely()).expect("the device polls");
        let data = slice.get_mapped_range().expect("the readback is mapped");
        let mut pixels = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h as usize {
            let start = y * row as usize;
            pixels.extend_from_slice(&data[start..start + (w * 4) as usize]);
        }
        drop(data);
        readback.unmap();
        self.atlas.trim();
        Frame { width: w, height: h, pixels }
    }
}

/// The bytes of one four-float vector, native-endian.
fn quad_bytes_of_vector(v: [f32; 4]) -> Vec<u8> {
    v.iter().flat_map(|f| f.to_ne_bytes()).collect()
}

/// The shift that makes glyphon place a shaped run where the CPU path does. cosmic-text draws the CPU glyphs at the
/// truncated line position (`truncf`), glyphon adds the rounded one; they differ by one device pixel when the line
/// position has a fraction of 0.5 or more (found by the golden cross-check, M4-10). The run is one line (no wrapping).
fn baseline_shift(buffer: &Buffer) -> f32 {
    buffer.layout_runs().next().map_or(0.0, |line| line.line_y.round() - line.line_y.trunc())
}

/// Shapes one run of text with the bundled font, at its device size, as the CPU path does (no hinting, no wrapping).
fn shape(fs: &mut FontSystem, run: &TextRun) -> Buffer {
    let mut buffer = Buffer::new(fs, Metrics::new(run.size, run.line));
    {
        let mut shaped = buffer.borrow_with(fs);
        shaped.set_size(None, None);
        shaped.set_wrap(Wrap::None);
        shaped.set_text(&run.text, &attrs(run.weight), Shaping::Advanced, None);
        shaped.shape_until_scroll(false);
    }
    buffer
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(scale: f32, commands: Vec<Command>) -> DrawList {
        DrawList { width: 20, height: 20, scale, background: [0, 0, 0, 0], commands }
    }

    #[test]
    fn a_border_is_its_outer_rectangle_with_a_hole_of_the_radius_less_the_widest_side() {
        // Outer 10x10 with radius 2 and 1 px on each side: the hole is 8x8 at (1, 1), its radius 2 - 1 = 1; scale 2.
        let steps = plan(&list(
            2.0,
            vec![Command::Border {
                rect: [0.0, 0.0, 10.0, 10.0],
                radius: 2.0,
                widths: [1.0; 4],
                color: [255, 0, 0, 255],
            }],
        ));
        assert_eq!(
            steps,
            vec![Step::Quads(vec![Quad {
                rect: [0.0, 0.0, 20.0, 20.0],
                inner: [2.0, 2.0, 16.0, 16.0],
                params: [4.0, 2.0, 1.0, 0.0],
                color: [1.0, 0.0, 0.0, 1.0],
            }])]
        );
    }

    #[test]
    fn a_border_wider_than_its_box_has_no_hole() {
        let steps = plan(&list(
            1.0,
            vec![Command::Border { rect: [0.0, 0.0, 10.0, 10.0], radius: 0.0, widths: [6.0; 4], color: [0; 4] }],
        ));
        let Step::Quads(quads) = &steps[0] else {
            panic!("one step of quads");
        };
        assert_eq!(quads[0].params[2], 0.0, "no hole");
    }

    #[test]
    fn text_between_two_rectangles_splits_the_quads_so_the_paint_order_holds() {
        let rect = Command::Rect { rect: [0.0, 0.0, 5.0, 5.0], radius: 0.0, color: [0, 0, 0, 255] };
        let text = Command::Text { text: "a".into(), x: 1.0, y: 1.0, size: 10.0, weight: 400, color: [0; 4] };
        let steps = plan(&list(1.0, vec![rect.clone(), text, rect]));
        let kinds: Vec<&str> = steps
            .iter()
            .map(|step| match step {
                Step::Quads(quads) if quads.len() == 1 => "quad",
                Step::Quads(_) => "many quads",
                Step::Text(runs) if runs.len() == 1 => "text",
                Step::Text(_) => "many texts",
            })
            .collect();
        assert_eq!(kinds, ["quad", "text", "quad"]);
    }

    #[test]
    fn text_is_planned_in_device_pixels_with_the_line_height_of_its_size() {
        let text = Command::Text { text: "a".into(), x: 1.0, y: 2.0, size: 10.0, weight: 700, color: [1, 2, 3, 4] };
        let steps = plan(&list(2.0, vec![text]));
        assert_eq!(
            steps,
            vec![Step::Text(vec![TextRun {
                text: "a".into(),
                left: 2.0,
                top: 4.0,
                size: 20.0,
                line: 25.0,
                weight: 700,
                color: [1, 2, 3, 4],
            }])]
        );
    }

    /// The first row with a pixel that is not the background (`None` for an empty frame).
    fn first_ink_row(frame: &Frame, background: [u8; 4]) -> Option<u32> {
        (0..frame.height).find(|&y| {
            let row = &frame.pixels[(y * frame.width * 4) as usize..((y + 1) * frame.width * 4) as usize];
            row.as_chunks::<4>().0.iter().any(|px| *px != background)
        })
    }

    /// Text on the GPU sits on the rows where the CPU path puts it: glyphon rounds the line position, cosmic-text
    /// truncates it (see `baseline_shift`). Needs lavapipe; without `KACHEL_LAVAPIPE_ICD` the test has nothing to compare.
    #[test]
    fn text_on_the_gpu_starts_on_the_row_of_the_cpu_text() {
        let Ok(icd) = std::env::var("KACHEL_LAVAPIPE_ICD") else {
            return;
        };
        std::env::set_var("VK_ICD_FILENAMES", icd);
        let background = [15, 23, 42, 255];
        let mut fs = crate::font_system();
        for size in [9.0, 12.0, 14.0, 18.0, 24.0, 30.0] {
            let mut painter = crate::paint::Painter::new(&mut fs, 160, 60, 1.0, background).expect("a surface");
            painter.text("Kachel 12:34", 4.0, 4.0, size, 400, [255, 255, 255, 255]);
            let list = painter.finish();
            let cpu = crate::cpu::render(&list, &mut fs);
            let gpu = Gpu::new().expect("lavapipe renders").render(&list, &mut fs);
            let rows = (first_ink_row(&cpu, background), first_ink_row(&gpu, background));
            assert!(rows.0.is_some(), "the CPU text at size {size} has ink");
            assert_eq!(rows.0, rows.1, "the first ink row at size {size}");
        }
    }
}
