//! wlr-layer-shell integration.
//!
//! Layer surfaces are deliberately kept separate from xdg windows. Smithay
//! owns their output-relative layout and exclusive zones, while this manager
//! owns their lifetime and input policy.

use smithay::{
    backend::renderer::utils::RendererSurfaceStateUserData,
    desktop::{layer_map_for_output, LayerSurface as DesktopLayerSurface},
    output::Output,
    reexports::wayland_server::protocol::{wl_output::WlOutput, wl_surface::WlSurface},
    utils::{Logical, Point, Rectangle},
    wayland::compositor::with_states,
    wayland::shell::wlr_layer::{
        KeyboardInteractivity, Layer, LayerSurface as ProtocolLayerSurface, LayerSurfaceConfigure,
        WlrLayerShellHandler, WlrLayerShellState,
    },
};

use crate::Smallvil;

#[derive(Clone)]
pub(crate) struct LayerInfo {
    pub surface: DesktopLayerSurface,
    pub output: Output,
    pub layer: Layer,
    pub geometry: Rectangle<i32, Logical>,
}

struct LayerRecord {
    protocol: ProtocolLayerSurface,
    surface: DesktopLayerSurface,
    requested_output: Option<WlOutput>,
    output: Option<Output>,
    layer: Layer,
    namespace: String,
    mapped: bool,
    origin: Point<i32, Logical>,
}

#[derive(Default)]
pub(crate) struct LayerManager {
    records: Vec<LayerRecord>,
}

impl LayerManager {
    fn has_rendered_buffer(surface: &DesktopLayerSurface) -> bool {
        with_states(surface.wl_surface(), |states| {
            states
                .data_map
                .get::<RendererSurfaceStateUserData>()
                .and_then(|data| data.lock().ok())
                .is_some_and(|data| data.view().is_some())
        })
    }

    fn output_for(state: &Smallvil, requested: Option<&WlOutput>) -> Option<Output> {
        requested
            .and_then(Output::from_resource)
            .or_else(|| state.space.outputs().next().cloned())
    }

    /// Handle the first wl_surface commit. Layer shell requires the initial
    /// configure to be sent in response to this commit. Mapping before the
    /// configure lets Smithay calculate the size and exclusive zone.
    pub(crate) fn handle_commit(&mut self, state: &mut Smallvil, wl_surface: &WlSurface) {
        let Some(index) = self
            .records
            .iter()
            .position(|record| record.protocol.wl_surface() == wl_surface)
        else {
            return;
        };
        {
            let record = &mut self.records[index];
            if !record.protocol.alive() {
                return;
            }

            // SetLayer is a pending-state request, therefore the layer stored
            // at creation time is not necessarily the current render layer.
            record.layer = record.surface.layer();
            let output = record
                .output
                .clone()
                .or_else(|| Self::output_for(state, record.requested_output.as_ref()));
            let Some(output) = output else {
                return;
            };

            let mut map = layer_map_for_output(&output);
            if !record.mapped {
                if let Err(error) = map.map_layer(&record.surface) {
                    eprintln!(
                        "wlr-layer-shell: could not map {}: {error}",
                        record.namespace
                    );
                    return;
                }
                map.arrange();
                record.origin = state
                    .space
                    .output_geometry(&output)
                    .map(|geometry| geometry.loc)
                    .unwrap_or_default();
                let scale = output.current_scale().fractional_scale();
                record
                    .surface
                    .with_surfaces(|wl, data| crate::fractional::prefer(wl, data, scale));
                record.output = Some(output.clone());
                record.mapped = true;
                state.space.refresh();
            } else {
                // Requests such as SetLayer, SetAnchor or an exclusive-zone
                // change become current on commit. Re-arrange before sending
                // the next configure so the client sees the new geometry in
                // the same transaction.
                map.arrange();
            }
            drop(map);

            if record.protocol.has_pending_changes() {
                record.protocol.send_configure();
            }
        }
        state.pending_frame = true;

        // Exclusive keyboard layers are allowed to take focus only while an
        // actual buffer is being rendered and the session is unlocked. This
        // also keeps a transparent/unmapped layer from blocking the desktop.
        if let Some(surface) = self.exclusive_keyboard(state) {
            let keyboard = state.seat.get_keyboard().unwrap();
            if keyboard.current_focus().as_ref() != Some(&surface) {
                keyboard.set_focus(
                    state,
                    Some(surface),
                    smithay::utils::SERIAL_COUNTER.next_serial(),
                );
            }
        }
    }

    pub(crate) fn mapped_layers(&self) -> Vec<LayerInfo> {
        let mut layers = self
            .records
            .iter()
            .filter_map(|record| {
                let output = record.output.clone()?;
                if !record.mapped || !record.protocol.alive() {
                    return None;
                }
                let mut geometry = layer_map_for_output(&output).layer_geometry(&record.surface)?;
                geometry.loc += record.origin;
                Some(LayerInfo {
                    surface: record.surface.clone(),
                    output,
                    layer: record.layer,
                    geometry,
                })
            })
            .collect::<Vec<_>>();
        layers.sort_by_key(|item| layer_rank(item.layer));
        layers
    }

    pub(crate) fn under(
        &self,
        state: &Smallvil,
        point: Point<f64, Logical>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        if state.lock.is_some() {
            return None;
        }
        // A passive layer must not sit on top of server-side caption buttons.
        // Let the caption hit-test below handle those compositor-owned pixels.
        if state.caption_hit(point).is_some() {
            return None;
        }
        self.mapped_layers().into_iter().rev().find_map(|item| {
            if !matches!(item.layer, Layer::Top | Layer::Overlay) {
                return None;
            }
            let local = point - item.geometry.loc.to_f64();
            item.surface
                .surface_under(local, smithay::desktop::WindowSurfaceType::ALL)
                .map(|(surface, offset)| (surface, (offset + item.geometry.loc).to_f64()))
        })
    }

    pub(crate) fn focusable_under(
        &self,
        state: &Smallvil,
        point: Point<f64, Logical>,
    ) -> Option<WlSurface> {
        if state.lock.is_some() {
            return None;
        }
        self.mapped_layers()
            .into_iter()
            .rev()
            .find(|item| {
                matches!(item.layer, Layer::Top | Layer::Overlay)
                    && item.surface.can_receive_keyboard_focus()
                    && Self::has_rendered_buffer(&item.surface)
                    && item.geometry.to_f64().contains(point)
            })
            .map(|item| item.surface.wl_surface().clone())
    }

    /// Return the uppermost layer that explicitly requested exclusive keyboard
    /// interactivity. The caller must still avoid invoking this while locked.
    pub(crate) fn exclusive_keyboard(&self, state: &Smallvil) -> Option<WlSurface> {
        if state.lock.is_some() {
            return None;
        }
        self.mapped_layers().into_iter().rev().find_map(|item| {
            if !matches!(item.layer, Layer::Top | Layer::Overlay)
                || item.surface.cached_state().keyboard_interactivity
                    != KeyboardInteractivity::Exclusive
                || !Self::has_rendered_buffer(&item.surface)
            {
                return None;
            }
            Some(item.surface.wl_surface().clone())
        })
    }

    pub(crate) fn remove(&mut self, state: &mut Smallvil, surface: &ProtocolLayerSurface) {
        let Some(index) = self.records.iter().position(|r| r.protocol == *surface) else {
            return;
        };
        let record = self.records.remove(index);
        if let Some(output) = record.output {
            let mut map = layer_map_for_output(&output);
            map.unmap_layer(&record.surface);
        }
        state.space.refresh();
        state.pending_frame = true;
    }

    pub(crate) fn reflow(&mut self, state: &mut Smallvil) {
        let mut index = 0;
        while index < self.records.len() {
            let detached = self.records[index].mapped
                && self.records[index]
                    .output
                    .as_ref()
                    .is_some_and(|output| state.space.output_geometry(output).is_none());
            if !detached {
                index += 1;
                continue;
            }
            let record = self.records.remove(index);
            // A connector may disappear without the client destroying its
            // layer surface. Close it explicitly instead of keeping a stale
            // output/resource alive forever.
            record.protocol.send_close();
            if let Some(output) = record.output {
                layer_map_for_output(&output).unmap_layer(&record.surface);
            }
            state.pending_frame = true;
        }
        for record in self.records.iter_mut().filter(|r| r.mapped) {
            if let Some(output) = &record.output {
                let changed = layer_map_for_output(output).arrange();
                if let Some(geometry) = state.space.output_geometry(output) {
                    record.origin = geometry.loc;
                }
                if changed {
                    state.force_redraw = true;
                }
            }
        }
    }

    pub(crate) fn non_exclusive_zone(
        &self,
        state: &Smallvil,
        screen: Rectangle<i32, Logical>,
    ) -> Option<Rectangle<i32, Logical>> {
        state
            .space
            .outputs()
            .find(|output| state.space.output_geometry(output) == Some(screen))
            .map(|output| {
                let mut zone = layer_map_for_output(output).non_exclusive_zone();
                zone.loc += screen.loc;
                zone
            })
    }

    pub(crate) fn register(
        &mut self,
        surface: ProtocolLayerSurface,
        output: Option<WlOutput>,
        layer: Layer,
        namespace: String,
    ) {
        self.records.push(LayerRecord {
            protocol: surface.clone(),
            surface: DesktopLayerSurface::new(surface, namespace.clone()),
            requested_output: output,
            output: None,
            layer,
            namespace,
            mapped: false,
            origin: (0, 0).into(),
        });
    }
}

fn layer_rank(layer: Layer) -> u8 {
    match layer {
        Layer::Background => 0,
        Layer::Bottom => 1,
        Layer::Top => 3,
        Layer::Overlay => 4,
    }
}

impl Smallvil {
    /// Re-run output-relative layer placement after a resize or hotplug.
    pub(crate) fn reflow_layers(&mut self) {
        let mut layers = std::mem::take(&mut self.layers);
        layers.reflow(self);
        self.layers = layers;
    }
}

impl WlrLayerShellHandler for Smallvil {
    fn shell_state(&mut self) -> &mut WlrLayerShellState {
        &mut self.layer_shell_state
    }

    fn new_layer_surface(
        &mut self,
        surface: ProtocolLayerSurface,
        output: Option<WlOutput>,
        layer: Layer,
        namespace: String,
    ) {
        self.layers.register(surface, output, layer, namespace);
        self.pending_frame = true;
    }

    fn new_popup(
        &mut self,
        parent: ProtocolLayerSurface,
        popup: smithay::wayland::shell::xdg::PopupSurface,
    ) {
        crate::fractional::inherit(popup.wl_surface(), parent.wl_surface());
        let _ = self
            .popups
            .track_popup(smithay::desktop::PopupKind::Xdg(popup));
        self.pending_frame = true;
    }

    fn ack_configure(&mut self, _surface: WlSurface, _configure: LayerSurfaceConfigure) {
        let mut layers = std::mem::take(&mut self.layers);
        layers.reflow(self);
        self.layers = layers;
        self.pending_frame = true;
    }

    fn layer_destroyed(&mut self, surface: ProtocolLayerSurface) {
        let mut layers = std::mem::take(&mut self.layers);
        layers.remove(self, &surface);
        self.layers = layers;
    }
}

smithay::delegate_layer_shell!(Smallvil);
