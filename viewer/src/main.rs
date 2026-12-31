#[path = "../../shared/display.rs"]
mod display;
mod input;
mod render;
#[path = "../../shared/wire.rs"]
mod wire;

use render::Renderer;
use std::{
    error::Error,
    io::{self, BufReader, Write},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
    window::{Window, WindowId},
};
use wire::Frame;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn backends() -> wgpu::Backends {
    if cfg!(target_os = "macos") {
        wgpu::Backends::METAL
    } else {
        wgpu::Backends::VULKAN
    }
}
fn instance() -> wgpu::Instance {
    wgpu::Instance::new(&wgpu::InstanceDescriptor {
        backends: backends(),
        ..Default::default()
    })
}
fn set_cursor(window: &Window, icon: wire::CursorIcon) {
    use winit::window::CursorIcon as NativeCursorIcon;
    window.set_cursor(match icon {
        wire::CursorIcon::Default => NativeCursorIcon::Default,
        wire::CursorIcon::EwResize => NativeCursorIcon::EwResize,
        wire::CursorIcon::NsResize => NativeCursorIcon::NsResize,
        wire::CursorIcon::NwseResize => NativeCursorIcon::NwseResize,
        wire::CursorIcon::NeswResize => NativeCursorIcon::NeswResize,
    });
}
fn vendor(id: u32) -> &'static str {
    match id {
        0x1002 | 0x1022 => "AMD",
        0x10de => "NVIDIA",
        0x8086 => "Intel",
        0x106b => "Apple",
        _ => "",
    }
}
struct Gpu {
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
}
impl Gpu {
    fn open(instance: &wgpu::Instance, surface: Option<&wgpu::Surface<'_>>) -> Result<Self> {
        let selector = std::env::var("VETRUNE_GPU")
            .unwrap_or_default()
            .to_lowercase();
        let hardware = std::env::var("VETRUNE_HARDWARE").as_deref() == Ok("1");
        let mut choices = instance.enumerate_adapters(backends());
        choices.sort_by_key(|a| match a.get_info().device_type {
            wgpu::DeviceType::DiscreteGpu => 0,
            wgpu::DeviceType::IntegratedGpu => 1,
            wgpu::DeviceType::VirtualGpu => 2,
            wgpu::DeviceType::Other => 3,
            wgpu::DeviceType::Cpu => 4,
        });
        let adapter=choices.into_iter().find(|a|{
            let info=a.get_info();
            let name=format!("{} {}",vendor(info.vendor),info.name).to_lowercase();
            name.contains(&selector) && (!hardware || matches!(info.device_type,wgpu::DeviceType::DiscreteGpu|wgpu::DeviceType::IntegratedGpu))
            && surface.is_none_or(|s|a.is_surface_supported(s))
        }).ok_or("No matching GPU for this display. Check the driver, --adapters and VETRUNE_GPU. For software Vulkan set VETRUNE_HARDWARE=0.")?;
        let info = adapter.get_info();
        eprintln!(
            "Vetrune: {:?} · {} · {:?}",
            info.backend, info.name, info.device_type
        );
        if info.device_type == wgpu::DeviceType::Cpu {
            vetrune_log::warn("software_renderer");
            eprintln!(
                "Software Vulkan adapter selected. Install the host GPU driver to enable acceleration."
            );
        }
        let (device, queue) = pollster::block_on(
            adapter.request_device(&crate::render::timing::descriptor(&adapter)),
        )?;
        Ok(Self {
            adapter,
            device,
            queue,
        })
    }
}

// Non-interactive end-to-end check. Accept a key frame on stdin, render via
// the platform's real wgpu backend, and optionally write the RGBA readback.
fn check() -> Result<()> {
    let f = Frame::read(&Frame::default(), &mut io::stdin().lock())?;
    let gpu = Gpu::open(&instance(), None)?;
    let (width, height) = (f.width, f.height);
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let size = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("check"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());
    let mut renderer = Renderer::new(
        &gpu.device,
        format,
        gpu.device.limits().max_storage_buffers_per_shader_stage > 0,
    );
    if renderer.draw(&gpu.device, &gpu.queue, &view, width, height, &f) {
        thread::sleep(Duration::from_millis(550));
        renderer.draw(&gpu.device, &gpu.queue, &view, width, height, &f);
    }
    let stride = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buf = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: stride as u64 * height as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buf,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(stride),
                rows_per_image: Some(height),
            },
        },
        size,
    );
    gpu.queue.submit([encoder.finish()]);
    let (tx, rx) = mpsc::channel();
    buf.slice(..).map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r);
    });
    gpu.device.poll(wgpu::PollType::Wait)?;
    rx.recv()??;
    let bytes = buf.slice(..).get_mapped_range();
    let mut output = std::env::args_os()
        .nth(2)
        .map(std::fs::File::create)
        .transpose()?;
    let mut varied = false;
    for row in bytes.chunks(stride as usize) {
        let pixels = &row[..width as usize * 4];
        varied |= pixels.chunks_exact(4).any(|p| p != &bytes[..4]);
        if let Some(file) = output.as_mut() {
            file.write_all(pixels)?;
        }
    }
    if !varied {
        return Err("uniform framebuffer".into());
    }
    eprintln!(
        "Rendered {} layers at {width}×{height}; readback OK",
        f.layers.len()
    );
    Ok(())
}

struct Native {
    window: Arc<Window>,
    gpu: Gpu,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    renderer: Renderer,
}
impl Native {
    fn new(event_loop: &ActiveEventLoop) -> Result<Self> {
        let window = Arc::new(
            event_loop.create_window(
                Window::default_attributes()
                    .with_fullscreen(
                        (std::env::var("VETRUNE_FULLSCREEN").as_deref() == Ok("1"))
                            .then_some(winit::window::Fullscreen::Borderless(None)),
                    )
                    .with_title("Vetrune Desktop")
                    .with_inner_size(LogicalSize::new(1120, 700))
                    .with_min_inner_size(LogicalSize::new(480, 300)),
            )?,
        );
        let size = window.inner_size();
        let instance = instance();
        let surface = instance.create_surface(window.clone())?;
        let gpu = Gpu::open(&instance, Some(&surface))?;
        let info = gpu.adapter.get_info();
        window.set_title(&format!(
            "Vetrune Desktop  ·  {:?}  ·  {}",
            info.backend, info.name
        ));
        let mut config = surface
            .get_default_config(&gpu.adapter, size.width.max(1), size.height.max(1))
            .ok_or("no compatible surface")?;
        let caps = surface.get_capabilities(&gpu.adapter);
        if let Some(format) = caps.formats.iter().find(|f| !f.is_srgb()) {
            config.format = *format;
        }
        config.present_mode = wgpu::PresentMode::AutoVsync;
        config.desired_maximum_frame_latency = 2;
        surface.configure(&gpu.device, &config);
        let renderer = Renderer::new(&gpu.device, config.format, false);
        Ok(Self {
            window,
            gpu,
            surface,
            config,
            renderer,
        })
    }
    fn resize(&mut self) {
        let size = self.window.inner_size();
        if size.width > 0 && size.height > 0 {
            self.config.width = size.width;
            self.config.height = size.height;
            self.surface.configure(&self.gpu.device, &self.config);
        }
    }
    fn draw(&mut self, frame: &Frame) -> Result<bool> {
        let output = match self.surface.get_current_texture() {
            Ok(tex) => tex,
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                self.resize();
                return Ok(true);
            }
            Err(wgpu::SurfaceError::Timeout) => return Ok(true),
            Err(e) => return Err(e.into()),
        };
        let view = output.texture.create_view(&Default::default());
        let again = self.renderer.draw(
            &self.gpu.device,
            &self.gpu.queue,
            &view,
            self.config.width,
            self.config.height,
            frame,
        );
        self.window.pre_present_notify();
        output.present();
        Ok(again)
    }
}

enum Notice {
    Ready,
    Closed(String),
}
type Inbox = Arc<Mutex<Option<Frame>>>;
struct Session {
    child: Child,
}
impl Session {
    fn connect(proxy: EventLoopProxy<Notice>, latest: Inbox) -> Result<Self> {
        let name =
            std::env::var("VETRUNE_CONTAINER").unwrap_or_else(|_| "vetrune-gpu-wayland-1".into());
        if name.is_empty() || name.starts_with('-') {
            return Err("invalid container name".into());
        }
        let mut command = if let Some(relay) = std::env::var_os("VETRUNE_RELAY") {
            let mut cmd = Command::new(relay);
            cmd.arg("--relay")
                .env(
                    "DISPLAY",
                    std::env::var_os("VETRUNE_RELAY_DISPLAY").ok_or("missing X display")?,
                )
                .env(
                    "XDG_RUNTIME_DIR",
                    std::env::var_os("VETRUNE_RELAY_RUNTIME").ok_or("missing runtime directory")?,
                )
                .env(
                    "XAUTHORITY",
                    std::env::var_os("VETRUNE_RELAY_XAUTHORITY").ok_or("missing X authority")?,
                );
            cmd
        } else {
            let mut cmd = Command::new("docker");
            cmd.args(["exec", "-i", &name, "/usr/local/bin/desktop", "--relay"]);
            cmd
        };
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let mut input = BufReader::with_capacity(128 * 1024, child.stdout.take().unwrap());
        thread::spawn(move || {
            let mut frame = Frame::default();
            loop {
                match Frame::read(&frame, &mut input) {
                    Ok(next) => frame = next,
                    Err(e) => {
                        let _ = proxy.send_event(Notice::Closed(e.to_string()));
                        break;
                    }
                }
                let wake = latest.lock().unwrap().replace(frame.clone()).is_none();
                if wake && proxy.send_event(Notice::Ready).is_err() {
                    break;
                }
            }
        });
        Ok(Self { child })
    }
    fn send(&mut self, packets: Vec<[i32; 3]>) -> io::Result<()> {
        if packets.is_empty() {
            return Ok(());
        }
        let mut bytes = Vec::with_capacity(packets.len() * 12);
        for value in packets.into_iter().flatten() {
            bytes.extend(value.to_le_bytes());
        }
        self.child.stdin.as_mut().unwrap().write_all(&bytes)
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        for _ in 0..20 {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
struct App {
    native: Option<Native>,
    proxy: EventLoopProxy<Notice>,
    session: Option<Session>,
    input: input::Input,
    latest: Inbox,
    frame: Frame,
    dirty: bool,
    occluded: bool,
    next: Instant,
    failed: Option<String>,
}
impl App {
    fn fail(&mut self, el: &ActiveEventLoop, message: String) {
        self.failed = Some(message);
        el.exit();
    }
}
impl ApplicationHandler<Notice> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.native.is_some() {
            return;
        }
        match Native::new(el).and_then(|native| {
            self.session = Some(Session::connect(self.proxy.clone(), self.latest.clone())?);
            self.native = Some(native);
            Ok(())
        }) {
            Ok(()) => (),
            Err(err) => self.fail(el, err.to_string()),
        }
    }
    fn user_event(&mut self, el: &ActiveEventLoop, msg: Notice) {
        match msg {
            Notice::Ready => {
                let next = self.latest.lock().unwrap().take();
                if let Some(f) = next {
                    let size_changed = (self.frame.width, self.frame.height) != (f.width, f.height);
                    let cursor_changed = self.frame.cursor != f.cursor;
                    self.frame = f;
                    if cursor_changed && let Some(native) = self.native.as_ref() {
                        set_cursor(&native.window, self.frame.cursor);
                    }
                    // Report the new frame grid before forwarding any pointer events.
                    if size_changed && let Some(session) = &mut self.session {
                        let size = [3, self.frame.width as i32, self.frame.height as i32];
                        if let Err(err) = session.send(vec![size]) {
                            self.fail(el, err.to_string());
                            return;
                        }
                    }
                    self.dirty = true;
                }
            }
            Notice::Closed(e) => self.fail(el, format!("Desktop stream disconnected: {e}")),
        }
    }
    fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(native) = self.native.as_mut() else {
            return;
        };
        let size = native.window.inner_size();
        let packets = self.input.event(
            &event,
            [size.width, size.height],
            [self.frame.width, self.frame.height],
        );
        if self.frame.width > 0
            && let Err(e) = self.session.as_mut().unwrap().send(packets)
        {
            return self.fail(el, e.to_string());
        }
        match event {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::Resized(_) => {
                native.resize();
                self.dirty = true;
            }
            WindowEvent::Occluded(flag) => {
                self.occluded = flag;
                self.dirty = true;
            }
            WindowEvent::RedrawRequested => {
                self.dirty = true;
                let now = Instant::now();
                if self.occluded
                    || self.frame.layers.is_empty()
                    || size.width == 0
                    || size.height == 0
                    || now < self.next
                {
                    return;
                }
                // Local transitions can outlive the last frame from the shell.
                let hz = self.frame.fps_limit.clamp(30, 180);
                self.next = now + Duration::from_nanos(1_000_000_000u64.div_ceil(u64::from(hz)));
                match native.draw(&self.frame) {
                    Ok(again) => self.dirty = again,
                    Err(e) => self.fail(el, e.to_string()),
                }
            }
            _ => (),
        }
    }
    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        el.set_control_flow(ControlFlow::Wait);
        if self.dirty
            && !self.occluded
            && !self.frame.layers.is_empty()
            && let Some(n) = self.native.as_ref()
        {
            let size = n.window.inner_size();
            if size.width == 0 || size.height == 0 {
                return;
            }
            if Instant::now() >= self.next {
                n.window.request_redraw();
            } else {
                el.set_control_flow(ControlFlow::WaitUntil(self.next));
            }
        }
    }
}
fn main() -> Result<()> {
    let _log = vetrune_log::init("viewer");
    let result = run_viewer();
    if result.is_err() {
        vetrune_log::error("renderer_failed");
    }
    result
}
fn run_viewer() -> Result<()> {
    if std::env::args().nth(1).as_deref() == Some("--adapters") {
        let adapters = instance().enumerate_adapters(backends());
        if adapters.is_empty() {
            return Err("No adapters found".into());
        }
        for a in adapters {
            let i = a.get_info();
            println!(
                "{:?} · {} {} · {:?} · {}",
                i.backend,
                vendor(i.vendor),
                i.name,
                i.device_type,
                i.driver
            );
        }
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("--check") {
        return check();
    }
    let event_loop = EventLoop::<Notice>::with_user_event().build()?;
    let mut app = App {
        native: None,
        proxy: event_loop.create_proxy(),
        session: None,
        input: Default::default(),
        latest: Default::default(),
        frame: Frame::default(),
        dirty: false,
        occluded: false,
        next: Instant::now(),
        failed: None,
    };
    event_loop.run_app(&mut app)?;
    if let Some(err) = app.failed {
        return Err(err.into());
    }
    Ok(())
}
