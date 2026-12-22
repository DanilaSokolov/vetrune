use std::time::Duration;

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{Bind, Frame, Offscreen, Renderer, Texture, gles::GlesTexture},
    },
    backend::winit::{self, WinitEvent},
    output::{Mode, Output, PhysicalProperties, Subpixel},
    reexports::calloop::EventLoop,
    utils::{Buffer as BufferCoord, Size, Transform},
};

use crate::{CalloopData, Smallvil};

pub fn init_winit(
    event_loop: &mut EventLoop<CalloopData>,
    data: &mut CalloopData,
) -> Result<
    impl FnMut(&mut Smallvil) -> Result<bool, Box<dyn std::error::Error>>,
    Box<dyn std::error::Error>,
> {
    let state = &mut data.state;

    let (width, height) = std::env::var("VETRUNE_RESOLUTION")
        .ok()
        .and_then(|value| {
            let (w, h) = value.split_once('x')?;
            let size = (w.parse::<u32>().ok()?, h.parse::<u32>().ok()?);
            ((1024..=5120).contains(&size.0) && (720..=2880).contains(&size.1)).then_some(size)
        })
        .unwrap_or((1440, 900));
    let (mut backend, winit) =
        winit::init_from_attributes::<smithay::backend::renderer::gles::GlesRenderer>(
            smithay::reexports::winit::window::Window::default_attributes()
                .with_inner_size(smithay::reexports::winit::dpi::PhysicalSize::new(
                    width, height,
                ))
                .with_title("Vetrune Wayland")
                .with_decorations(false),
        )?;

    let mode = Mode {
        size: backend.window_size(),
        refresh: crate::MAX_HZ * 1000,
    };

    let output = Output::new(
        "winit".to_string(),
        PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: "Smithay".into(),
            model: "Winit".into(),
        },
    );
    let _global = output.create_global::<Smallvil>(&data.display_handle);
    output.change_current_state(
        Some(mode),
        Some(Transform::Flipped180),
        None,
        Some((0, 0).into()),
    );
    output.set_preferred(mode);

    state.space.map_output(&output, (0, 0));

    let mut scene = None;
    let mut exporter: Option<crate::export::Exporter> = None;
    let mut logical_target: Option<GlesTexture> = None;

    event_loop
        .handle()
        .insert_source(winit, move |event, _, data| {
            let state = &mut data.state;

            match event {
                WinitEvent::Resized { size, .. } => {
                    if !size.is_empty() {
                        state.resize_nested(size.w, size.h);
                    }
                }
                WinitEvent::Input(event) => {
                    // Geometry, focus and grabs can change without a surface commit.
                    state.pending_frame = true;
                    state.process_input_event(event);
                }
                WinitEvent::Redraw => {
                    state.pending_frame = true;
                    state.force_redraw = true;
                }
                WinitEvent::CloseRequested => state.stopped = true,
                _ => (),
            };
        })?;

    // Drawing is independent of host redraw requests. The event loop invokes
    // this only after dispatching ready input, IPC and Wayland requests.
    Ok(move |state: &mut Smallvil| {
        let physical_size = backend.window_size();
        if physical_size.is_empty() {
            return Ok(false);
        }
        state.space.refresh();
        let (logical_width, logical_height) = state.output_size();
        let logical_size: Size<i32, smithay::utils::Physical> =
            (logical_width.max(1), logical_height.max(1)).into();
        let eco_glass = state.eco_glass();
        if let Some(lock) = &mut state.lock {
            scene = None;
            logical_target = None;
            if let Some(viewer) = &state.viewer {
                viewer.publish(lock.frame(
                    logical_size.w as u32,
                    logical_size.h as u32,
                    eco_glass,
                ));
            } else {
                // In a Cage session the outer viewer is the display. Keep
                // its private X input window blank even if it disconnects.
                use smithay::backend::renderer::{Frame, Renderer};
                let rect = smithay::utils::Rectangle::from_size(physical_size);
                {
                    let (renderer, mut target) = backend.bind()?;
                    let mut frame =
                        renderer.render(&mut target, physical_size, Transform::Normal)?;
                    frame.clear([0., 0., 0., 1.].into(), &[rect])?;
                    let _ = frame.finish()?;
                }
                backend.submit(Some(&[rect]))?;
                let _ = lock.frame(
                    logical_size.w as u32,
                    logical_size.h as u32,
                    eco_glass,
                );
            }
            state.force_redraw = false;
            return Ok(false);
        }
        let animating = if let Some(viewer) = &state.viewer {
            // Do not run the software shadow/glass passes behind the native viewer.
            scene = None;
            logical_target = None;
            let exporter = exporter.get_or_insert_with(Default::default);
            let layers = exporter.capture(state, backend.renderer(), logical_size)?;
            viewer.publish(layers);
            false
        } else {
            exporter = None;
            if logical_size == physical_size {
                logical_target = None;
                if scene.is_none() {
                    scene = Some(crate::scene::Scene::new(backend.renderer(), logical_size)?);
                }
                let scene = scene.as_mut().unwrap();
                // Query only after binding the swapchain (the scene uses an FBO).
                backend.bind()?;
                let age = backend.buffer_age().unwrap_or_default();
                let changed = {
                    let (renderer, mut framebuffer) = backend.bind()?;
                    scene.render(state, renderer, &mut framebuffer, age, logical_size)?
                };
                if let Some(damage) = changed {
                    backend.submit(Some(&[damage]))?;
                    state.presented += 1;
                }
                scene.animating()
            } else {
                let target_size = Size::<i32, BufferCoord>::new(logical_size.w, logical_size.h);
                if logical_target.as_ref().map(Texture::size) != Some(target_size) {
                    logical_target = Some(
                        backend
                            .renderer()
                            .create_buffer(Fourcc::Abgr8888, target_size)?,
                    );
                    scene = None;
                }
                if scene.is_none() {
                    scene = Some(crate::scene::Scene::new(backend.renderer(), logical_size)?);
                }
                let scene = scene.as_mut().unwrap();
                let changed = {
                    let renderer = backend.renderer();
                    let mut target = renderer.bind(logical_target.as_mut().unwrap())?;
                    scene.render(state, renderer, &mut target, 0, logical_size)?
                };
                if changed.is_some() {
                    let rect = smithay::utils::Rectangle::from_size(physical_size);
                    {
                        let (renderer, mut framebuffer) = backend.bind()?;
                        let mut frame =
                            renderer.render(&mut framebuffer, physical_size, Transform::Normal)?;
                        frame.clear([0., 0., 0., 1.].into(), &[rect])?;
                        frame.render_texture_from_to(
                            logical_target.as_ref().unwrap(),
                            smithay::utils::Rectangle::<i32, BufferCoord>::from_size(
                                (logical_size.w, logical_size.h).into(),
                            )
                            .to_f64(),
                            rect,
                            &[rect],
                            &[],
                            Transform::Normal,
                            1.,
                            None,
                            &[],
                        )?;
                        let _ = frame.finish()?;
                    }
                    backend.submit(Some(&[rect]))?;
                    state.presented += 1;
                }
                scene.animating()
            }
        };
        state.force_redraw = false;

        // Frame callbacks can be requested even for commits without damage.
        // Minimized clients are resumed on restore instead of pacing idle frames.
        let time = state.start_time.elapsed();
        for window in state.space.elements() {
            if state.is_visible_window(window) || state.is_shell_window(window) {
                window.send_frame(&output, time, Some(Duration::ZERO), |_, _| {
                    Some(output.clone())
                });
            }
        }
        state.popups.cleanup();
        Ok(animating)
    })
}
