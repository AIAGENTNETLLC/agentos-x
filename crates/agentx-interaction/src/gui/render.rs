//! wgpu 29.0.3 + vello 0.9.0 渲染器实现（Linux-only）
//!
//! Phase3 实现：将 Phase2 standalone 验证过的 wgpu+vello API 集成进 crate。

use super::{GuiError, GuiResult};
use super::firstboot::FirstbootState;

/// wgpu + vello GPU 渲染器（Linux-only）
///
/// Phase3 真实现：持有真实 wgpu Device/Queue + vello::Renderer。
pub struct VelloRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    vello_renderer: vello::Renderer,
    width: u32,
    height: u32,
}

impl VelloRenderer {
    /// 同步构造器：wgpu Instance -> Adapter -> Device/Queue -> vello::Renderer。
    pub fn new(width: u32, height: u32) -> GuiResult<Self> {
        pollster::block_on(Self::new_async(width, height))
    }

    async fn new_async(width: u32, height: u32) -> GuiResult<Self> {
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());

        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::None,
                compatible_surface: None,
                force_fallback_adapter: false,
            })
            .await
            .map_err(|e| GuiError::RenderInit(format!("wgpu: no adapter: {}", e)))?;

        // vello 0.9 的 GPU 计算着色器（vello.flatten::draw_join 用 unpack2x16float）要求 naga 能力
        // SHADER_FLOAT16_IN_FLOAT32，由 wgpu Features::SHADER_F16 授予。
        //
        // GPU-less 健壮性（弱 Vulkan：qemu lavapipe / virtio-gpu / 老显卡软渲不支持 f16）：
        //   - adapter 支持 f16（NVIDIA/AMD/Intel 普遍支持）→ 请求 SHADER_F16 + vello GPU 计算路径。
        //   - adapter 不支持 f16 → 不请求该 feature + vello `use_cpu:true` 走 CPU 软渲：
        //     f16-依赖的 flatten/draw_join 等阶段在 CPU 跑（Rust 实现），不编译/验证那些 GPU 着色器，
        //     绕开 f16 要求 → 不再 panic 重启循环；GPU 仅做最终 blit（不需 f16）。
        //   这同时让 qemu（软件 Vulkan 无 f16）也能渲出 GUI 用于测试。
        // 运维/调试 override：AGENTX_GUI_FORCE_CPU_RENDER 真 → 强制当作无 f16 走 CPU 软渲
        // （headless/排障/在有 f16 的机器上验证软渲路径；不设则按 adapter 真实能力）。
        let force_cpu = std::env::var("AGENTX_GUI_FORCE_CPU_RENDER")
            .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
            .unwrap_or(false);
        let has_f16 = !force_cpu && adapter.features().contains(wgpu::Features::SHADER_F16);
        let required_features = if has_f16 {
            wgpu::Features::SHADER_F16
        } else {
            wgpu::Features::empty()
        };
        if !has_f16 {
            // stderr→journal+console（agentx-gui.service StandardError=journal+console），便于真机诊断降级。
            eprintln!(
                "[agentx-gui] adapter 不支持 SHADER_F16 → vello 切 CPU 软渲降级（弱 Vulkan/qemu）"
            );
        }
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("agentx-vello-renderer"),
                required_features,
                required_limits: wgpu::Limits::default(),
                memory_hints: Default::default(),
                experimental_features: Default::default(),
                trace: Default::default(),
            })
            .await
            .map_err(|e| GuiError::RenderInit(format!("wgpu device: {}", e)))?;

        let vello_renderer = vello::Renderer::new(
            &device,
            vello::RendererOptions {
                // 无 f16 → CPU 软渲降级（见上）；有 f16 → GPU 计算路径。
                use_cpu: !has_f16,
                antialiasing_support: vello::AaSupport::area_only(),
                num_init_threads: std::num::NonZeroUsize::new(1),
                pipeline_cache: None,
            },
        )
        .map_err(|e| GuiError::RenderInit(format!("vello Renderer::new: {}", e)))?;

        Ok(Self {
            device,
            queue,
            vello_renderer,
            width,
            height,
        })
    }

    /// 渲染一帧到离屏纹理（每帧调用，供 DRM page-flip）。
    pub fn render_frame(&mut self, _shell_state: &ShellState) -> GuiResult<()> {
        let texture = self.create_render_texture();
        let texture_view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut scene = self.build_scene();
        self.render_scene_to_texture_view(&mut scene, &texture_view)
    }

    /// 渲染一帧并回读为 RGBA 像素向量（供截图/测试使用）。
    pub fn render_to_png(&mut self) -> GuiResult<Vec<u8>> {
        let texture = self.create_render_texture();
        let texture_view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut scene = self.build_scene();
        self.render_scene_to_texture_view(&mut scene, &texture_view)?;
        self.readback_pixels(&texture)
    }


    /// 渲染外部提供的 vello Scene，回读为 RGBA 像素向量。
    ///
    /// 与 render_to_png 的区别：接受调用方构建好的 Scene（如 firstboot_ui）
    /// 而不是内部 build_scene 固定场景。复用同一 texture / readback 路径。
    pub fn render_external_scene_to_png(&mut self, scene: &vello::Scene) -> GuiResult<Vec<u8>> {
        let texture = self.create_render_texture();
        let texture_view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut owned_scene = scene.clone();
        self.render_scene_to_texture_view(&mut owned_scene, &texture_view)?;
        self.readback_pixels(&texture)
    }

    /// 渲染外部 Scene 回读 RGBA 供 DrmBackend::present 使用。
    pub fn render_external_scene_rgba(&mut self, scene: &vello::Scene) -> GuiResult<Vec<u8>> {
        self.render_external_scene_to_png(scene)
    }

    fn create_render_texture(&self) -> wgpu::Texture {
        self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("agentx_render_target"),
            size: wgpu::Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
    }

    /// AgentX 首配 UI 场景（深紫背景 + 白色圆角卡片 + teal accent + 紫色 badge）
    fn build_scene(&self) -> vello::Scene {
        let mut scene = vello::Scene::new();
        let w = self.width as f64;
        let h = self.height as f64;

        scene.fill(
            vello::peniko::Fill::NonZero,
            vello::kurbo::Affine::IDENTITY,
            vello::peniko::Color::from_rgba8(40, 14, 96, 255),
            None,
            &vello::kurbo::Rect::new(0.0, 0.0, w, h),
        );

        scene.fill(
            vello::peniko::Fill::NonZero,
            vello::kurbo::Affine::IDENTITY,
            vello::peniko::Color::from_rgba8(255, 255, 255, 240),
            None,
            &vello::kurbo::RoundedRect::new(w * 0.2, h * 0.3, w * 0.8, h * 0.7, 20.0),
        );

        scene.fill(
            vello::peniko::Fill::NonZero,
            vello::kurbo::Affine::IDENTITY,
            vello::peniko::Color::from_rgba8(27, 122, 140, 255),
            None,
            &vello::kurbo::Rect::new(w * 0.2, h * 0.715, w * 0.5, h * 0.758),
        );

        scene.fill(
            vello::peniko::Fill::NonZero,
            vello::kurbo::Affine::IDENTITY,
            vello::peniko::Color::from_rgba8(110, 67, 165, 200),
            None,
            &vello::kurbo::Circle::new((w / 2.0, h / 2.0), 60.0),
        );

        scene
    }

    fn render_scene_to_texture_view(
        &mut self,
        scene: &mut vello::Scene,
        texture_view: &wgpu::TextureView,
    ) -> GuiResult<()> {
        self.vello_renderer
            .render_to_texture(
                &self.device,
                &self.queue,
                scene,
                texture_view,
                &vello::RenderParams {
                    base_color: vello::peniko::Color::from_rgba8(0, 0, 0, 255),
                    width: self.width,
                    height: self.height,
                    antialiasing_method: vello::AaConfig::Area,
                },
            )
            .map_err(|e| GuiError::RenderInit(format!("vello render_to_texture: {}", e)))
    }

    /// GPU 纹理像素回读（wgpu 29 TexelCopy* API）
    fn readback_pixels(&self, texture: &wgpu::Texture) -> GuiResult<Vec<u8>> {
        let bpr_unaligned = self.width * 4;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let bpr = (bpr_unaligned + align - 1) / align * align;

        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: (bpr * self.height) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(bpr),
                    rows_per_image: Some(self.height),
                },
            },
            wgpu::Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit(std::iter::once(encoder.finish()));

        let slice = readback.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            tx.send(r).unwrap();
        });
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: None,
            })
            .map_err(|e| GuiError::RenderInit(format!("wgpu poll: {}", e)))?;
        rx.recv()
            .unwrap()
            .map_err(|e| GuiError::RenderInit(format!("map_async: {}", e)))?;

        let data = slice.get_mapped_range();
        let mut pixels: Vec<u8> =
            Vec::with_capacity((self.width * self.height * 4) as usize);
        for row in 0..self.height {
            let start = (row * bpr) as usize;
            pixels.extend_from_slice(&data[start..start + (self.width * 4) as usize]);
        }
        drop(data);
        readback.unmap();
        Ok(pixels)
    }
}

// Shell 状态

pub struct ShellState {
    pub cursor_x: f64,
    pub cursor_y: f64,
    pub firstboot_done: bool,
}

impl Default for ShellState {
    fn default() -> Self {
        Self {
            cursor_x: 0.0,
            cursor_y: 0.0,
            firstboot_done: false,
        }
    }
}

impl ShellState {
    pub fn handle_pointer_motion(&mut self, dx: f64, dy: f64, width: u32, height: u32) {
        self.cursor_x = (self.cursor_x + dx).clamp(0.0, width as f64 - 1.0);
        self.cursor_y = (self.cursor_y + dy).clamp(0.0, height as f64 - 1.0);
    }
}

// Scene building helpers (future施工阶段)

#[allow(dead_code)]
fn build_shell_chrome(
    _scene: &mut vello::Scene,
    _state: &ShellState,
    _width: u32,
    _height: u32,
) {}

#[allow(dead_code)]
fn build_firstboot_ui(
    _scene: &mut vello::Scene,
    _state: &FirstbootState,
    _width: u32,
    _height: u32,
) {}
