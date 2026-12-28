use std::{
    cell::{Ref, RefCell, RefMut},
    ffi::c_void,
    ptr::NonNull,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use blade_graphics as gpu;
use collections::HashMap;
use futures::channel::oneshot::Receiver;

use raw_window_handle as rwh;
use wayland_backend::client::ObjectId;
use wayland_client::WEnum;
use wayland_client::{
    Proxy,
    protocol::{wl_output, wl_surface},
};
use wayland_protocols::wp::viewporter::client::wp_viewport;
use wayland_protocols::xdg::decoration::zv1::client::zxdg_toplevel_decoration_v1;
use wayland_protocols::xdg::shell::client::xdg_surface;
use wayland_protocols::xdg::shell::client::xdg_toplevel::{self};
use wayland_protocols::{
    wp::fractional_scale::v1::client::wp_fractional_scale_v1,
    xdg::shell::client::xdg_toplevel::XdgToplevel,
};
use wayland_protocols_plasma::blur::client::org_kde_kwin_blur;
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1, zwlr_layer_surface_v1,
};

use crate::{
    AnyWindowHandle, Bounds, Decorations, Globals, GpuSpecs, LayerShellAnchor,
    LayerShellKeyboardInteractivity, LayerShellLayer, Modifiers, Output, Pixels, PlatformDisplay,
    PlatformInput, Point, PromptButton, PromptLevel, RequestFrameOptions, ResizeEdge, Size, Tiling,
    WaylandClientStatePtr, WindowAppearance, WindowBackgroundAppearance, WindowBounds,
    WindowControlArea, WindowControls, WindowDecorations, WindowParams, px, size,
};
use crate::{
    Capslock,
    platform::{
        PlatformAtlas, PlatformInputHandler, PlatformWindow,
        blade::{BladeContext, BladeRenderer, BladeSurfaceConfig},
        linux::wayland::{client::LayerMoveSync, display::WaylandDisplay, serial::SerialKind},
    },
};
use crate::{WindowKind, scene::Scene};

#[derive(Default)]
pub(crate) struct Callbacks {
    request_frame: Option<Box<dyn FnMut(RequestFrameOptions)>>,
    input: Option<Box<dyn FnMut(crate::PlatformInput) -> crate::DispatchEventResult>>,
    active_status_change: Option<Box<dyn FnMut(bool)>>,
    hover_status_change: Option<Box<dyn FnMut(bool)>>,
    resize: Option<Box<dyn FnMut(Size<Pixels>, f32)>>,
    moved: Option<Box<dyn FnMut()>>,
    should_close: Option<Box<dyn FnMut() -> bool>>,
    close: Option<Box<dyn FnOnce()>>,
    appearance_changed: Option<Box<dyn FnMut()>>,
}

struct RawWindow {
    window: *mut c_void,
    display: *mut c_void,
}

impl rwh::HasWindowHandle for RawWindow {
    fn window_handle(&self) -> Result<rwh::WindowHandle<'_>, rwh::HandleError> {
        let window = NonNull::new(self.window).unwrap();
        let handle = rwh::WaylandWindowHandle::new(window);
        Ok(unsafe { rwh::WindowHandle::borrow_raw(handle.into()) })
    }
}
impl rwh::HasDisplayHandle for RawWindow {
    fn display_handle(&self) -> Result<rwh::DisplayHandle<'_>, rwh::HandleError> {
        let display = NonNull::new(self.display).unwrap();
        let handle = rwh::WaylandDisplayHandle::new(display);
        Ok(unsafe { rwh::DisplayHandle::borrow_raw(handle.into()) })
    }
}

#[derive(Debug)]
struct InProgressConfigure {
    size: Option<Size<Pixels>>,
    fullscreen: bool,
    maximized: bool,
    resizing: bool,
    tiling: Tiling,
}

pub(crate) enum WaylandWindowRole {
    Xdg {
        xdg_surface: xdg_surface::XdgSurface,
        toplevel: xdg_toplevel::XdgToplevel,
        decoration: Option<zxdg_toplevel_decoration_v1::ZxdgToplevelDecorationV1>,
    },
    Layer {
        layer_surface: zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
        keyboard_interactivity: LayerShellKeyboardInteractivity,
        margin: (i32, i32, i32, i32),
        committed_margin: (i32, i32),
        drag_grab: Option<Point<Pixels>>,
    },
}

pub struct WaylandWindowState {
    role: WaylandWindowRole,
    acknowledged_first_configure: bool,
    pub surface: wl_surface::WlSurface,
    app_id: Option<String>,
    appearance: WindowAppearance,
    blur: Option<org_kde_kwin_blur::OrgKdeKwinBlur>,
    viewport: Option<wp_viewport::WpViewport>,
    outputs: HashMap<ObjectId, Output>,
    display: Option<(ObjectId, Output)>,
    target_output: Option<wl_output::WlOutput>,
    globals: Globals,
    renderer: BladeRenderer,
    bounds: Bounds<Pixels>,
    scale: f32,
    input_handler: Option<PlatformInputHandler>,
    decorations: WindowDecorations,
    background_appearance: WindowBackgroundAppearance,
    fullscreen: bool,
    maximized: bool,
    tiling: Tiling,
    window_bounds: Bounds<Pixels>,
    client: WaylandClientStatePtr,
    handle: AnyWindowHandle,
    active: bool,
    hovered: bool,
    in_progress_configure: Option<InProgressConfigure>,
    resize_throttle: bool,
    pending_resize: Option<Size<Pixels>>,
    desired_programmatic_size: Option<(Size<Pixels>, Instant)>,
    in_progress_window_controls: Option<WindowControls>,
    window_controls: WindowControls,
    client_inset: Option<Pixels>,
    lock_fixed_size: bool,
}

#[derive(Clone)]
pub struct WaylandWindowStatePtr {
    state: Rc<RefCell<WaylandWindowState>>,
    callbacks: Rc<RefCell<Callbacks>>,
}

impl WaylandWindowState {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        handle: AnyWindowHandle,
        surface: wl_surface::WlSurface,
        role: WaylandWindowRole,
        appearance: WindowAppearance,
        viewport: Option<wp_viewport::WpViewport>,
        client: WaylandClientStatePtr,
        globals: Globals,
        gpu_context: &BladeContext,
        options: WindowParams,
        target_output: Option<wl_output::WlOutput>,
    ) -> anyhow::Result<Self> {
        let renderer = {
            let raw_window = RawWindow {
                window: surface.id().as_ptr().cast::<c_void>(),
                display: surface
                    .backend()
                    .upgrade()
                    .unwrap()
                    .display_ptr()
                    .cast::<c_void>(),
            };
            let config = BladeSurfaceConfig {
                size: gpu::Extent {
                    width: options.bounds.size.width.0.max(1.0) as u32,
                    height: options.bounds.size.height.0.max(1.0) as u32,
                    depth: 1,
                },
                transparent: true,
            };
            BladeRenderer::new(gpu_context, &raw_window, config)?
        };

        Ok(Self {
            role,
            acknowledged_first_configure: false,
            surface,
            app_id: None,
            blur: None,
            viewport,
            globals,
            outputs: HashMap::default(),
            display: None,
            target_output,
            renderer,
            bounds: options.bounds,
            scale: 1.0,
            input_handler: None,
            decorations: WindowDecorations::Client,
            background_appearance: WindowBackgroundAppearance::Opaque,
            fullscreen: false,
            maximized: false,
            tiling: Tiling::default(),
            window_bounds: options.bounds,
            in_progress_configure: None,
            resize_throttle: false,
            pending_resize: None,
            desired_programmatic_size: None,
            client,
            appearance,
            handle,
            active: false,
            hovered: false,
            in_progress_window_controls: None,
            window_controls: WindowControls::default(),
            client_inset: None,
            lock_fixed_size: !options.is_resizable || options.kind == WindowKind::PopUp,
        })
    }

    pub fn is_transparent(&self) -> bool {
        self.decorations == WindowDecorations::Client
            || self.background_appearance != WindowBackgroundAppearance::Opaque
    }

    pub fn primary_output_scale(&mut self) -> i32 {
        let mut scale = 1;
        let mut current_output = self.display.take();
        for (id, output) in self.outputs.iter() {
            if let Some((_, output_data)) = &current_output {
                if output.scale > output_data.scale {
                    current_output = Some((id.clone(), output.clone()));
                }
            } else {
                current_output = Some((id.clone(), output.clone()));
            }
            scale = scale.max(output.scale);
        }
        self.display = current_output;
        scale
    }

    pub fn inset(&self) -> Pixels {
        match self.decorations {
            WindowDecorations::Server => px(0.0),
            WindowDecorations::Client => self.client_inset.unwrap_or(px(0.0)),
        }
    }
}

pub(crate) struct WaylandWindow(pub WaylandWindowStatePtr);
pub enum ImeInput {
    InsertText(String),
    SetMarkedText(String),
    UnmarkText,
    DeleteText,
}

impl Drop for WaylandWindow {
    fn drop(&mut self) {
        let mut state = self.0.state.borrow_mut();
        let surface_id = state.surface.id();
        let client = state.client.clone();

        state.renderer.destroy();
        if let Some(blur) = &state.blur {
            blur.release();
        }
        if let Some(viewport) = &state.viewport {
            viewport.destroy();
        }
        match &state.role {
            WaylandWindowRole::Xdg {
                xdg_surface,
                toplevel,
                decoration,
            } => {
                if let Some(decoration) = decoration {
                    decoration.destroy();
                }
                toplevel.destroy();
                xdg_surface.destroy();
            }
            WaylandWindowRole::Layer { layer_surface, .. } => {
                layer_surface.destroy();
            }
        }
        state.surface.destroy();

        let state_ptr = self.0.clone();
        state
            .globals
            .executor
            .spawn(async move {
                state_ptr.close();
                client.drop_window(&surface_id)
            })
            .detach();
        drop(state);
    }
}

impl WaylandWindow {
    fn borrow(&self) -> Ref<'_, WaylandWindowState> {
        self.0.state.borrow()
    }

    fn borrow_mut(&self) -> RefMut<'_, WaylandWindowState> {
        self.0.state.borrow_mut()
    }

    pub fn new(
        handle: AnyWindowHandle,
        globals: Globals,
        gpu_context: &BladeContext,
        client: WaylandClientStatePtr,
        params: WindowParams,
        appearance: WindowAppearance,
        parent: Option<XdgToplevel>,
        target_output: Option<wl_output::WlOutput>,
    ) -> anyhow::Result<(Self, ObjectId)> {
        let surface = globals.compositor.create_surface(&globals.qh, ());

        let role = if let (Some(layer_opts), Some(layer_shell)) =
            (params.layer_shell.as_ref(), globals.layer_shell.as_ref())
        {
            let layer_surface = layer_shell.get_layer_surface(
                &surface,
                target_output.as_ref(),
                layer_opts.layer.to_wlr(),
                layer_opts.namespace.clone(),
                &globals.qh,
                surface.id(),
            );
            layer_surface.set_anchor(layer_opts.anchor.to_wlr());
            layer_surface.set_exclusive_zone(layer_opts.exclusive_zone);
            let (top, right, bottom, left) = layer_opts.margin;
            layer_surface.set_margin(top, right, bottom, left);
            layer_surface.set_keyboard_interactivity(
                layer_opts
                    .keyboard_interactivity
                    .to_wlr(layer_surface.version()),
            );
            // wlr-layer-shell requires non-zero dimensions unless opposite edges are both anchored.
            let width = if layer_opts.anchor.left && layer_opts.anchor.right {
                0
            } else {
                params.bounds.size.width.0.max(1.0).round() as u32
            };
            let height = if layer_opts.anchor.top && layer_opts.anchor.bottom {
                0
            } else {
                params.bounds.size.height.0.max(1.0).round() as u32
            };
            layer_surface.set_size(width, height);
            WaylandWindowRole::Layer {
                layer_surface,
                keyboard_interactivity: layer_opts.keyboard_interactivity,
                margin: layer_opts.margin,
                committed_margin: (layer_opts.margin.0, layer_opts.margin.3),
                drag_grab: None,
            }
        } else {
            let xdg_surface = globals
                .wm_base
                .get_xdg_surface(&surface, &globals.qh, surface.id());
            let toplevel = xdg_surface.get_toplevel(&globals.qh, surface.id());

            if let Some(title) = params.titlebar.as_ref().and_then(|t| t.title.as_deref()) {
                toplevel.set_title(title.to_string());
            }

            if params.kind == WindowKind::Floating {
                toplevel.set_parent(parent.as_ref());
            }

            let lock_fixed_size = !params.is_resizable || params.kind == WindowKind::PopUp;
            if lock_fixed_size {
                let min_size = params.window_min_size.unwrap_or(params.bounds.size);
                toplevel.set_min_size(min_size.width.0 as i32, min_size.height.0 as i32);
                toplevel.set_max_size(min_size.width.0 as i32, min_size.height.0 as i32);
            } else if let Some(min_size) = params.window_min_size {
                toplevel.set_min_size(min_size.width.0 as i32, min_size.height.0 as i32);
            }

            let decoration =
                globals
                    .decoration_manager
                    .as_ref()
                    .map(|decoration_manager| {
                        decoration_manager.get_toplevel_decoration(
                            &toplevel,
                            &globals.qh,
                            surface.id(),
                        )
                    });

            WaylandWindowRole::Xdg {
                xdg_surface,
                toplevel,
                decoration,
            }
        };

        if let Some(fractional_scale_manager) = globals.fractional_scale_manager.as_ref() {
            fractional_scale_manager.get_fractional_scale(&surface, &globals.qh, surface.id());
        }

        let viewport = globals
            .viewporter
            .as_ref()
            .map(|viewporter| viewporter.get_viewport(&surface, &globals.qh, ()));

        let this = Self(WaylandWindowStatePtr {
            state: Rc::new(RefCell::new(WaylandWindowState::new(
                handle,
                surface.clone(),
                role,
                appearance,
                viewport,
                client,
                globals,
                gpu_context,
                params,
                target_output,
            )?)),
            callbacks: Rc::new(RefCell::new(Callbacks::default())),
        });

        // Initial commit happens in `map_window()` after fullscreen/app_id/decorations are configured.
        Ok((this, surface.id()))
    }
}

impl WaylandWindowStatePtr {
    pub fn handle(&self) -> AnyWindowHandle {
        self.state.borrow().handle
    }

    pub fn surface(&self) -> wl_surface::WlSurface {
        self.state.borrow().surface.clone()
    }

    pub fn toplevel(&self) -> Option<xdg_toplevel::XdgToplevel> {
        match &self.state.borrow().role {
            WaylandWindowRole::Xdg { toplevel, .. } => Some(toplevel.clone()),
            WaylandWindowRole::Layer { .. } => None,
        }
    }

    pub fn ptr_eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.state, &other.state)
    }

    pub fn frame(&self) {
        let pending_resize = {
            let mut state = self.state.borrow_mut();
            state.surface.frame(&state.globals.qh, state.surface.id());
            state.resize_throttle = false;
            let pending = state.pending_resize.take();
            if let Some(target) = pending {
                let w = target.width.0.round().max(1.0) as i32;
                let h = target.height.0.round().max(1.0) as i32;
                state.desired_programmatic_size =
                    Some((target, Instant::now() + Duration::from_millis(250)));
                match &state.role {
                    WaylandWindowRole::Xdg {
                        xdg_surface,
                        toplevel,
                        ..
                    } => {
                        if state.lock_fixed_size {
                            toplevel.set_min_size(w, h);
                            toplevel.set_max_size(w, h);
                        }
                        xdg_surface.set_window_geometry(0, 0, w, h);
                    }
                    WaylandWindowRole::Layer { layer_surface, .. } => {
                        layer_surface.set_size(w as u32, h as u32);
                    }
                }
            }
            pending
        };
        if let Some(target) = pending_resize {
            self.resize(target);
        }

        let mut cb = self.callbacks.borrow_mut();
        if let Some(fun) = cb.request_frame.as_mut() {
            fun(Default::default());
        }
    }

    pub fn handle_layer_surface_event(&self, event: zwlr_layer_surface_v1::Event) -> bool {
        match event {
            zwlr_layer_surface_v1::Event::Configure {
                serial,
                width,
                height,
            } => {
                let configured_size = if width > 0 && height > 0 {
                    Some(size(px(width as f32), px(height as f32)))
                } else {
                    None
                };
                {
                    let mut state = self.state.borrow_mut();
                    if let WaylandWindowRole::Layer { layer_surface, .. } = &state.role {
                        layer_surface.ack_configure(serial);
                    }
                    if let Some(new_size) = configured_size {
                        state.window_bounds = Bounds {
                            origin: Point::default(),
                            size: new_size,
                        };
                    }
                }
                if let Some(new_size) = configured_size {
                    self.resize(new_size);
                }
                let mut state = self.state.borrow_mut();
                let request_frame_callback = !state.acknowledged_first_configure;
                if request_frame_callback {
                    state.acknowledged_first_configure = true;
                    drop(state);
                    self.frame();
                }
                false
            }
            zwlr_layer_surface_v1::Event::Closed => true,
            _ => false,
        }
    }

    pub fn demote_layer_keyboard_focus(&self) {
        let mut state = self.state.borrow_mut();
        let should_commit = if let WaylandWindowRole::Layer {
            layer_surface,
            keyboard_interactivity,
            ..
        } = &mut state.role
            && *keyboard_interactivity == LayerShellKeyboardInteractivity::Exclusive
            && layer_surface.version() >= 4
        {
            *keyboard_interactivity = LayerShellKeyboardInteractivity::OnDemand;
            layer_surface.set_keyboard_interactivity(
                zwlr_layer_surface_v1::KeyboardInteractivity::OnDemand,
            );
            true
        } else {
            false
        };
        if should_commit && state.acknowledged_first_configure {
            state.surface.commit();
        }
    }

    pub fn promote_layer_keyboard_focus(&self) {
        let mut state = self.state.borrow_mut();
        let should_commit = if let WaylandWindowRole::Layer {
            layer_surface,
            keyboard_interactivity,
            ..
        } = &mut state.role
            && *keyboard_interactivity == LayerShellKeyboardInteractivity::OnDemand
        {
            *keyboard_interactivity = LayerShellKeyboardInteractivity::Exclusive;
            layer_surface.set_keyboard_interactivity(
                zwlr_layer_surface_v1::KeyboardInteractivity::Exclusive,
            );
            true
        } else {
            false
        };
        if should_commit && state.acknowledged_first_configure {
            state.surface.commit();
        }
    }

    pub fn confirm_layer_drag_margin(&self, applied_top: i32, applied_left: i32) {
        let mut state = self.state.borrow_mut();
        if let WaylandWindowRole::Layer {
            committed_margin, ..
        } = &mut state.role
        {
            *committed_margin = (applied_top, applied_left);
        }
    }

    pub fn handle_layer_drag_motion(&self, position: Point<Pixels>) -> bool {
        let mut state = self.state.borrow_mut();
        let scale = state.scale.max(0.25);
        let win_w = state.bounds.size.width.0.round() as i32;
        let win_h = state.bounds.size.height.0.round() as i32;
        let max_bounds = state.display.as_ref().map(|(_, output)| {
            let out_w = (output.bounds.size.width.0 as f32 / scale).round() as i32;
            let out_h = (output.bounds.size.height.0 as f32 / scale).round() as i32;
            ((out_w - win_w).max(0), (out_h - win_h).max(0))
        });

        let applied = match &mut state.role {
            WaylandWindowRole::Layer {
                layer_surface,
                margin,
                committed_margin,
                drag_grab: Some(grab),
                ..
            } => {
                // Wayland pointer coords are relative to the compositor's committed origin,
                // so `committed_margin + (position - grab)` stays exact even across fast drags.
                let mut new_left = (committed_margin.1 as f32 + position.x.0 - grab.x.0)
                    .round() as i32;
                let mut new_top = (committed_margin.0 as f32 + position.y.0 - grab.y.0)
                    .round() as i32;
                new_left = new_left.max(0);
                new_top = new_top.max(0);
                if let Some((max_x, max_y)) = max_bounds {
                    new_left = new_left.min(max_x);
                    new_top = new_top.min(max_y);
                }
                if new_left != margin.3 || new_top != margin.0 {
                    margin.0 = new_top;
                    margin.3 = new_left;
                    layer_surface.set_margin(margin.0, margin.1, margin.2, margin.3);
                    Some((new_top, new_left))
                } else {
                    None
                }
            }
            _ => return false,
        };
        if let Some((applied_top, applied_left)) = applied {
            state.surface.commit();
            state.globals.display.sync(
                &state.globals.qh,
                LayerMoveSync {
                    surface_id: state.surface.id(),
                    applied_top,
                    applied_left,
                },
            );
        }
        true
    }

    pub fn end_layer_drag(&self) -> bool {
        let mut state = self.state.borrow_mut();
        if let WaylandWindowRole::Layer {
            margin,
            committed_margin,
            drag_grab,
            ..
        } = &mut state.role
        {
            *committed_margin = (margin.0, margin.3);
            drag_grab.take().is_some()
        } else {
            false
        }
    }

    pub fn handle_xdg_surface_event(&self, event: xdg_surface::Event) {
        if let xdg_surface::Event::Configure { serial } = event {
            {
                let mut state = self.state.borrow_mut();
                if let Some(window_controls) = state.in_progress_window_controls.take() {
                    state.window_controls = window_controls;

                    drop(state);
                    let mut callbacks = self.callbacks.borrow_mut();
                    if let Some(appearance_changed) = callbacks.appearance_changed.as_mut() {
                        appearance_changed();
                    }
                }
            }
            {
                let mut state = self.state.borrow_mut();

                if let Some(mut configure) = state.in_progress_configure.take() {
                    let got_unmaximized = state.maximized && !configure.maximized;
                    state.fullscreen = configure.fullscreen;
                    state.maximized = configure.maximized;
                    state.tiling = configure.tiling;
                    // Limit interactive resizes to once per vblank
                    if configure.resizing && state.resize_throttle {
                        return;
                    } else if configure.resizing {
                        state.resize_throttle = true;
                    }
                    let mut skip_stale_configure = false;
                    if !configure.resizing && !configure.fullscreen && !configure.maximized {
                        if state.pending_resize.is_some() {
                            skip_stale_configure = true;
                        } else if let Some((desired, deadline)) = state.desired_programmatic_size {
                            let matches_desired = configure.size.is_some_and(|s| {
                                (s.width.0 - desired.width.0).abs() <= 1.0
                                    && (s.height.0 - desired.height.0).abs() <= 1.0
                            });
                            if matches_desired {
                                // Compositor confirmed our programmatic size (up to ±1px fractional rounding).
                                state.desired_programmatic_size = None;
                                skip_stale_configure = true;
                            } else if Instant::now() >= deadline {
                                state.desired_programmatic_size = None;
                            } else {
                                skip_stale_configure = true;
                            }
                        }
                    } else {
                        state.desired_programmatic_size = None;
                    }
                    if !skip_stale_configure {
                        if !configure.fullscreen && !configure.maximized {
                            configure.size = if got_unmaximized {
                                Some(state.window_bounds.size)
                            } else {
                                compute_outer_size(state.inset(), configure.size, state.tiling)
                            };
                            if let Some(size) = configure.size {
                                state.window_bounds = Bounds {
                                    origin: Point::default(),
                                    size,
                                };
                            }
                        }
                        drop(state);
                        if let Some(size) = configure.size {
                            self.resize(size);
                        }
                    }
                }
            }
            let mut state = self.state.borrow_mut();
            let window_geometry = inset_by_tiling(
                state.bounds.map_origin(|_| px(0.0)),
                state.inset(),
                state.tiling,
            )
            .map(|v| v.0 as i32)
            .map_size(|v| if v <= 0 { 1 } else { v });

            if let WaylandWindowRole::Xdg { xdg_surface, .. } = &state.role {
                xdg_surface.ack_configure(serial);
                xdg_surface.set_window_geometry(
                    window_geometry.origin.x,
                    window_geometry.origin.y,
                    window_geometry.size.width,
                    window_geometry.size.height,
                );
            }

            let request_frame_callback = !state.acknowledged_first_configure;
            if request_frame_callback {
                state.acknowledged_first_configure = true;
                drop(state);
                self.frame();
            }
        }
    }

    pub fn handle_toplevel_decoration_event(&self, event: zxdg_toplevel_decoration_v1::Event) {
        if let zxdg_toplevel_decoration_v1::Event::Configure { mode } = event {
            match mode {
                WEnum::Value(zxdg_toplevel_decoration_v1::Mode::ServerSide) => {
                    {
                        let mut state = self.state.borrow_mut();
                        state.decorations = WindowDecorations::Server;
                        update_window(state);
                    }
                    if let Some(mut appearance_changed) =
                        self.callbacks.borrow_mut().appearance_changed.as_mut()
                    {
                        appearance_changed();
                    }
                }
                WEnum::Value(zxdg_toplevel_decoration_v1::Mode::ClientSide) => {
                    {
                        let mut state = self.state.borrow_mut();
                        state.decorations = WindowDecorations::Client;
                        update_window(state);
                    }
                    if let Some(mut appearance_changed) =
                        self.callbacks.borrow_mut().appearance_changed.as_mut()
                    {
                        appearance_changed();
                    }
                }
                WEnum::Value(_) => {
                    log::warn!("Unknown decoration mode");
                }
                WEnum::Unknown(v) => {
                    log::warn!("Unknown decoration mode: {}", v);
                }
            }
        }
    }

    pub fn handle_fractional_scale_event(&self, event: wp_fractional_scale_v1::Event) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            self.rescale(scale as f32 / 120.0);
        }
    }

    pub fn handle_toplevel_event(&self, event: xdg_toplevel::Event) -> bool {
        match event {
            xdg_toplevel::Event::Configure {
                width,
                height,
                states,
            } => {
                let mut size = if width == 0 || height == 0 {
                    None
                } else {
                    Some(size(px(width as f32), px(height as f32)))
                };

                let states = extract_states::<xdg_toplevel::State>(&states);

                let mut tiling = Tiling::default();
                let mut fullscreen = false;
                let mut maximized = false;
                let mut resizing = false;

                for state in states {
                    match state {
                        xdg_toplevel::State::Maximized => {
                            maximized = true;
                        }
                        xdg_toplevel::State::Fullscreen => {
                            fullscreen = true;
                        }
                        xdg_toplevel::State::Resizing => resizing = true,
                        xdg_toplevel::State::TiledTop => {
                            tiling.top = true;
                        }
                        xdg_toplevel::State::TiledLeft => {
                            tiling.left = true;
                        }
                        xdg_toplevel::State::TiledRight => {
                            tiling.right = true;
                        }
                        xdg_toplevel::State::TiledBottom => {
                            tiling.bottom = true;
                        }
                        _ => {
                            // noop
                        }
                    }
                }

                if fullscreen || maximized {
                    tiling = Tiling::tiled();
                }

                let mut state = self.state.borrow_mut();
                state.in_progress_configure = Some(InProgressConfigure {
                    size,
                    fullscreen,
                    maximized,
                    resizing,
                    tiling,
                });

                false
            }
            xdg_toplevel::Event::Close => {
                let mut cb = self.callbacks.borrow_mut();
                if let Some(mut should_close) = cb.should_close.take() {
                    let result = (should_close)();
                    cb.should_close = Some(should_close);
                    if result {
                        drop(cb);
                        self.close();
                    }
                    result
                } else {
                    true
                }
            }
            xdg_toplevel::Event::WmCapabilities { capabilities } => {
                let mut window_controls = WindowControls::default();

                let states = extract_states::<xdg_toplevel::WmCapabilities>(&capabilities);

                for state in states {
                    match state {
                        xdg_toplevel::WmCapabilities::Maximize => {
                            window_controls.maximize = true;
                        }
                        xdg_toplevel::WmCapabilities::Minimize => {
                            window_controls.minimize = true;
                        }
                        xdg_toplevel::WmCapabilities::Fullscreen => {
                            window_controls.fullscreen = true;
                        }
                        xdg_toplevel::WmCapabilities::WindowMenu => {
                            window_controls.window_menu = true;
                        }
                        _ => {}
                    }
                }

                let mut state = self.state.borrow_mut();
                state.in_progress_window_controls = Some(window_controls);
                false
            }
            _ => false,
        }
    }

    #[allow(clippy::mutable_key_type)]
    pub fn handle_surface_event(
        &self,
        event: wl_surface::Event,
        outputs: HashMap<ObjectId, Output>,
    ) {
        let mut state = self.state.borrow_mut();

        match event {
            wl_surface::Event::Enter { output } => {
                let id = output.id();

                let Some(output) = outputs.get(&id) else {
                    return;
                };

                state.outputs.insert(id, output.clone());

                let scale = state.primary_output_scale();

                // We use `PreferredBufferScale` instead to set the scale if it's available
                if state.surface.version() < wl_surface::EVT_PREFERRED_BUFFER_SCALE_SINCE {
                    state.surface.set_buffer_scale(scale);
                    drop(state);
                    self.rescale(scale as f32);
                }
            }
            wl_surface::Event::Leave { output } => {
                state.outputs.remove(&output.id());

                let scale = state.primary_output_scale();

                // We use `PreferredBufferScale` instead to set the scale if it's available
                if state.surface.version() < wl_surface::EVT_PREFERRED_BUFFER_SCALE_SINCE {
                    state.surface.set_buffer_scale(scale);
                    drop(state);
                    self.rescale(scale as f32);
                }
            }
            wl_surface::Event::PreferredBufferScale { factor } => {
                // We use `WpFractionalScale` instead to set the scale if it's available
                if state.globals.fractional_scale_manager.is_none() {
                    state.surface.set_buffer_scale(factor);
                    drop(state);
                    self.rescale(factor as f32);
                }
            }
            _ => {}
        }
    }

    pub fn handle_ime(&self, ime: ImeInput) {
        let mut state = self.state.borrow_mut();
        if let Some(mut input_handler) = state.input_handler.take() {
            drop(state);
            match ime {
                ImeInput::InsertText(text) => {
                    input_handler.replace_text_in_range(None, &text);
                }
                ImeInput::SetMarkedText(text) => {
                    input_handler.replace_and_mark_text_in_range(None, &text, None);
                }
                ImeInput::UnmarkText => {
                    input_handler.unmark_text();
                }
                ImeInput::DeleteText => {
                    if let Some(marked) = input_handler.marked_text_range() {
                        input_handler.replace_text_in_range(Some(marked), "");
                    }
                }
            }
            self.state.borrow_mut().input_handler = Some(input_handler);
        }
    }

    pub fn get_ime_area(&self) -> Option<Bounds<Pixels>> {
        let mut state = self.state.borrow_mut();
        let mut bounds: Option<Bounds<Pixels>> = None;
        if let Some(mut input_handler) = state.input_handler.take() {
            drop(state);
            let range = input_handler
                .marked_text_range()
                .or_else(|| input_handler.selected_text_range(true).map(|s| s.range))
                .unwrap_or(0..0);
            bounds = input_handler.bounds_for_range(range.start..range.start);
            self.state.borrow_mut().input_handler = Some(input_handler);
        }
        bounds
    }

    pub fn has_input_handler(&self) -> bool {
        self.state.borrow().input_handler.is_some()
    }

    pub fn set_size_and_scale(&self, size: Option<Size<Pixels>>, scale: Option<f32>) {
        let (size, scale, surface_id, client) = {
            let mut state = self.state.borrow_mut();
            if size.is_none_or(|size| size == state.bounds.size)
                && scale.is_none_or(|scale| scale == state.scale)
            {
                return;
            }
            if let Some(size) = size {
                state.bounds.size = size;
            }
            if let Some(scale) = scale {
                state.scale = scale;
            }
            let device_bounds = state.bounds.to_device_pixels(state.scale);
            state.renderer.update_drawable_size(device_bounds.size);
            (
                state.bounds.size,
                state.scale,
                state.surface.id(),
                state.client.clone(),
            )
        };

        client.clamp_mouse_location_for_surface(&surface_id, size);

        if let Some(ref mut fun) = self.callbacks.borrow_mut().resize {
            fun(size, scale);
        }

        {
            let state = self.state.borrow();
            if let Some(viewport) = &state.viewport {
                viewport.set_destination(
                    size.width.0.round().max(1.0) as i32,
                    size.height.0.round().max(1.0) as i32,
                );
            }
            sync_opaque_region(&state);
        }
    }

    pub fn resize(&self, size: Size<Pixels>) {
        self.set_size_and_scale(Some(size), None);
    }

    pub fn rescale(&self, scale: f32) {
        self.set_size_and_scale(None, Some(scale));
    }

    pub fn close(&self) {
        let mut callbacks = self.callbacks.borrow_mut();
        if let Some(fun) = callbacks.close.take() {
            fun()
        }
    }

    pub fn handle_input(&self, input: PlatformInput) {
        if let Some(ref mut fun) = self.callbacks.borrow_mut().input
            && !fun(input.clone()).propagate
        {
            return;
        }
        if let PlatformInput::KeyDown(event) = input
            && event.keystroke.modifiers.is_subset_of(&Modifiers::shift())
            && let Some(key_char) = &event.keystroke.key_char
        {
            let mut state = self.state.borrow_mut();
            if let Some(mut input_handler) = state.input_handler.take() {
                drop(state);
                input_handler.replace_text_in_range(None, key_char);
                self.state.borrow_mut().input_handler = Some(input_handler);
            }
        }
    }

    pub fn set_focused(&self, focus: bool) {
        self.state.borrow_mut().active = focus;
        if let Some(ref mut fun) = self.callbacks.borrow_mut().active_status_change {
            fun(focus);
        }
    }

    pub fn set_hovered(&self, focus: bool) {
        self.state.borrow_mut().hovered = focus;
        if let Some(ref mut fun) = self.callbacks.borrow_mut().hover_status_change {
            fun(focus);
        }
    }

    pub fn set_appearance(&mut self, appearance: WindowAppearance) {
        self.state.borrow_mut().appearance = appearance;

        let mut callbacks = self.callbacks.borrow_mut();
        if let Some(ref mut fun) = callbacks.appearance_changed {
            (fun)()
        }
    }

    pub fn primary_output_scale(&self) -> i32 {
        self.state.borrow_mut().primary_output_scale()
    }
}

fn extract_states<'a, S: TryFrom<u32> + 'a>(states: &'a [u8]) -> impl Iterator<Item = S> + 'a
where
    <S as TryFrom<u32>>::Error: 'a,
{
    states
        .chunks_exact(4)
        .flat_map(TryInto::<[u8; 4]>::try_into)
        .map(u32::from_ne_bytes)
        .flat_map(S::try_from)
}

impl rwh::HasWindowHandle for WaylandWindow {
    fn window_handle(&self) -> Result<rwh::WindowHandle<'_>, rwh::HandleError> {
        let surface = self.0.surface().id().as_ptr() as *mut libc::c_void;
        let c_ptr = NonNull::new(surface).ok_or(rwh::HandleError::Unavailable)?;
        let handle = rwh::WaylandWindowHandle::new(c_ptr);
        let raw_handle = rwh::RawWindowHandle::Wayland(handle);
        Ok(unsafe { rwh::WindowHandle::borrow_raw(raw_handle) })
    }
}

impl rwh::HasDisplayHandle for WaylandWindow {
    fn display_handle(&self) -> Result<rwh::DisplayHandle<'_>, rwh::HandleError> {
        let display = self
            .0
            .surface()
            .backend()
            .upgrade()
            .ok_or(rwh::HandleError::Unavailable)?
            .display_ptr() as *mut libc::c_void;

        let c_ptr = NonNull::new(display).ok_or(rwh::HandleError::Unavailable)?;
        let handle = rwh::WaylandDisplayHandle::new(c_ptr);
        let raw_handle = rwh::RawDisplayHandle::Wayland(handle);
        Ok(unsafe { rwh::DisplayHandle::borrow_raw(raw_handle) })
    }
}

impl PlatformWindow for WaylandWindow {
    fn bounds(&self) -> Bounds<Pixels> {
        self.borrow().bounds
    }

    fn is_maximized(&self) -> bool {
        self.borrow().maximized
    }

    fn window_bounds(&self) -> WindowBounds {
        let state = self.borrow();
        if state.fullscreen {
            WindowBounds::Fullscreen(state.window_bounds)
        } else if state.maximized {
            WindowBounds::Maximized(state.window_bounds)
        } else {
            drop(state);
            WindowBounds::Windowed(self.bounds())
        }
    }

    fn inner_window_bounds(&self) -> WindowBounds {
        let state = self.borrow();
        if state.fullscreen {
            WindowBounds::Fullscreen(state.window_bounds)
        } else if state.maximized {
            WindowBounds::Maximized(state.window_bounds)
        } else {
            let inset = state.inset();
            drop(state);
            WindowBounds::Windowed(self.bounds().inset(inset))
        }
    }

    fn content_size(&self) -> Size<Pixels> {
        self.borrow().bounds.size
    }

    fn resize(&mut self, target_size: Size<Pixels>) {
        let mut state = self.borrow_mut();
        let rounded = size(
            px(target_size.width.0.round().max(1.0)),
            px(target_size.height.0.round().max(1.0)),
        );
        if state.acknowledged_first_configure {
            // Coalesce rapid programmatic resizes (e.g. scroll zoom) to one atomic swapchain resize per vblank.
            if state.pending_resize.is_none() && state.bounds.size == rounded {
                return;
            }
            state.pending_resize = Some(rounded);
            return;
        }

        let w = rounded.width.0 as i32;
        let h = rounded.height.0 as i32;
        match &state.role {
            WaylandWindowRole::Xdg {
                xdg_surface,
                toplevel,
                ..
            } => {
                if state.lock_fixed_size {
                    toplevel.set_min_size(w, h);
                    toplevel.set_max_size(w, h);
                }
                xdg_surface.set_window_geometry(0, 0, w, h);
            }
            WaylandWindowRole::Layer { layer_surface, .. } => {
                layer_surface.set_size(w as u32, h as u32);
            }
        }
        state.pending_resize = Some(rounded);
    }

    fn scale_factor(&self) -> f32 {
        self.borrow().scale
    }

    fn appearance(&self) -> WindowAppearance {
        self.borrow().appearance
    }

    fn display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        let state = self.borrow();
        state.display.as_ref().map(|(id, display)| {
            Rc::new(WaylandDisplay {
                id: id.clone(),
                name: display.name.clone(),
                bounds: display.bounds.to_pixels(state.scale),
            }) as Rc<dyn PlatformDisplay>
        })
    }

    fn mouse_position(&self) -> Point<Pixels> {
        self.borrow()
            .client
            .get_client()
            .borrow()
            .mouse_location
            .unwrap_or_default()
    }

    fn modifiers(&self) -> Modifiers {
        self.borrow().client.get_client().borrow().modifiers
    }

    fn capslock(&self) -> Capslock {
        self.borrow().client.get_client().borrow().capslock
    }

    fn set_input_handler(&mut self, input_handler: PlatformInputHandler) {
        let had_input_handler = self.borrow().input_handler.is_some();
        let client = self.borrow().client.clone();
        self.borrow_mut().input_handler = Some(input_handler);
        if !had_input_handler {
            client.enable_ime();
        }
    }

    fn take_input_handler(&mut self) -> Option<PlatformInputHandler> {
        self.borrow_mut().input_handler.take()
    }

    fn disable_ime(&self) {
        let state = self.borrow();
        state.client.disable_ime();
    }

    fn prompt(
        &self,
        _level: PromptLevel,
        _msg: &str,
        _detail: Option<&str>,
        _answers: &[PromptButton],
    ) -> Option<Receiver<usize>> {
        None
    }

    fn activate(&self) {
        let state = self.borrow();
        if let WaylandWindowRole::Layer {
            keyboard_interactivity,
            ..
        } = &state.role
        {
            if *keyboard_interactivity != LayerShellKeyboardInteractivity::None {
                let client = state.client.clone();
                let surface_id = state.surface.id();
                drop(state);
                client.activate_layer_surface(&surface_id);
            }
            return;
        }
        // Try to request an activation token. Even though the activation is likely going to be rejected,
        // KWin and Mutter can use the app_id to visually indicate we're requesting attention.
        if let (Some(activation), Some(app_id)) = (&state.globals.activation, state.app_id.clone())
        {
            state.client.set_pending_activation(state.surface.id());
            let token = activation.get_activation_token(&state.globals.qh, ());
            // The serial isn't exactly important here, since the activation is probably going to be rejected anyway.
            let serial = state.client.get_serial(SerialKind::MousePress);
            token.set_app_id(app_id);
            token.set_serial(serial, &state.globals.seat);
            token.set_surface(&state.surface);
            token.commit();
        }
    }

    fn is_active(&self) -> bool {
        self.borrow().active
    }

    fn is_hovered(&self) -> bool {
        self.borrow().hovered
    }

    fn set_title(&mut self, title: &str) {
        if let WaylandWindowRole::Xdg { toplevel, .. } = &self.borrow().role {
            toplevel.set_title(title.to_string());
        }
    }

    fn set_app_id(&mut self, app_id: &str) {
        let mut state = self.borrow_mut();
        if let WaylandWindowRole::Xdg { toplevel, .. } = &state.role {
            toplevel.set_app_id(app_id.to_owned());
        }
        state.app_id = Some(app_id.to_owned());
    }

    fn map_window(&mut self) -> anyhow::Result<()> {
        self.borrow().surface.commit();
        Ok(())
    }

    fn set_background_appearance(&self, background_appearance: WindowBackgroundAppearance) {
        let mut state = self.borrow_mut();
        state.background_appearance = background_appearance;
        update_window(state);
    }

    fn minimize(&self) {
        if let WaylandWindowRole::Xdg { toplevel, .. } = &self.borrow().role {
            toplevel.set_minimized();
        }
    }

    fn zoom(&self) {
        let state = self.borrow();
        if let WaylandWindowRole::Xdg { toplevel, .. } = &state.role {
            if !state.maximized {
                toplevel.set_maximized();
            } else {
                toplevel.unset_maximized();
            }
        }
    }

    fn toggle_fullscreen(&self) {
        let state = self.borrow();
        if let WaylandWindowRole::Xdg { toplevel, .. } = &state.role {
            if !state.fullscreen {
                toplevel.set_fullscreen(state.target_output.as_ref());
            } else {
                toplevel.unset_fullscreen();
            }
            if state.acknowledged_first_configure {
                state.surface.commit();
            }
        }
    }

    fn is_fullscreen(&self) -> bool {
        self.borrow().fullscreen
    }

    fn on_request_frame(&self, callback: Box<dyn FnMut(RequestFrameOptions)>) {
        self.0.callbacks.borrow_mut().request_frame = Some(callback);
    }

    fn on_input(&self, callback: Box<dyn FnMut(PlatformInput) -> crate::DispatchEventResult>) {
        self.0.callbacks.borrow_mut().input = Some(callback);
    }

    fn on_active_status_change(&self, callback: Box<dyn FnMut(bool)>) {
        self.0.callbacks.borrow_mut().active_status_change = Some(callback);
    }

    fn on_hover_status_change(&self, callback: Box<dyn FnMut(bool)>) {
        self.0.callbacks.borrow_mut().hover_status_change = Some(callback);
    }

    fn on_resize(&self, callback: Box<dyn FnMut(Size<Pixels>, f32)>) {
        self.0.callbacks.borrow_mut().resize = Some(callback);
    }

    fn on_moved(&self, callback: Box<dyn FnMut()>) {
        self.0.callbacks.borrow_mut().moved = Some(callback);
    }

    fn on_should_close(&self, callback: Box<dyn FnMut() -> bool>) {
        self.0.callbacks.borrow_mut().should_close = Some(callback);
    }

    fn on_close(&self, callback: Box<dyn FnOnce()>) {
        self.0.callbacks.borrow_mut().close = Some(callback);
    }

    fn on_hit_test_window_control(&self, _callback: Box<dyn FnMut() -> Option<WindowControlArea>>) {
    }

    fn on_appearance_changed(&self, callback: Box<dyn FnMut()>) {
        self.0.callbacks.borrow_mut().appearance_changed = Some(callback);
    }

    fn draw(&self, scene: &Scene) {
        let mut state = self.borrow_mut();
        state.renderer.draw(scene);
    }

    fn completed_frame(&self) {
        let state = self.borrow();
        state.surface.commit();
    }

    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        let state = self.borrow();
        state.renderer.sprite_atlas().clone()
    }

    fn show_window_menu(&self, position: Point<Pixels>) {
        let state = self.borrow();
        if let WaylandWindowRole::Xdg { toplevel, .. } = &state.role {
            let serial = state.client.get_serial(SerialKind::MousePress);
            toplevel.show_window_menu(
                &state.globals.seat,
                serial,
                position.x.0 as i32,
                position.y.0 as i32,
            );
        }
    }

    fn start_window_move(&self) {
        let mut state_ref = self.borrow_mut();
        let state = &mut *state_ref;
        let mouse_loc = state.client.get_client().borrow().mouse_location;
        match &mut state.role {
            WaylandWindowRole::Xdg { toplevel, .. } => {
                let serial = state.client.get_serial(SerialKind::MousePress);
                toplevel._move(&state.globals.seat, serial);
            }
            WaylandWindowRole::Layer {
                margin,
                committed_margin,
                drag_grab,
                ..
            } => {
                *committed_margin = (margin.0, margin.3);
                *drag_grab = mouse_loc;
            }
        }
    }

    fn start_window_resize(&self, edge: crate::ResizeEdge) {
        let state = self.borrow();
        if let WaylandWindowRole::Xdg { toplevel, .. } = &state.role {
            toplevel.resize(
                &state.globals.seat,
                state.client.get_serial(SerialKind::MousePress),
                edge.to_xdg(),
            );
        }
    }

    fn set_input_region(&self, rects: Option<&[Bounds<Pixels>]>) {
        let state = self.borrow();
        match rects {
            Some(rects) => {
                let region = state.globals.compositor.create_region(&state.globals.qh, ());
                for rect in rects {
                    let x = f32::from(rect.origin.x).round() as i32;
                    let y = f32::from(rect.origin.y).round() as i32;
                    let w = f32::from(rect.size.width).round().max(0.0) as i32;
                    let h = f32::from(rect.size.height).round().max(0.0) as i32;
                    if w > 0 && h > 0 {
                        region.add(x, y, w, h);
                    }
                }
                state.surface.set_input_region(Some(&region));
                region.destroy();
            }
            None => {
                state.surface.set_input_region(None);
            }
        }
        state.surface.commit();
    }

    fn start_file_drag(
        &self,
        uri_list: &str,
        gnome_uri_list: &str,
        icon: Option<crate::FileDragIcon>,
    ) -> bool {
        let (client, surface) = {
            let state = self.borrow();
            (state.client.clone(), state.surface.clone())
        };
        client.start_file_drag(&surface, uri_list, gnome_uri_list, icon)
    }

    fn window_decorations(&self) -> Decorations {
        let state = self.borrow();
        match state.decorations {
            WindowDecorations::Server => Decorations::Server,
            WindowDecorations::Client => Decorations::Client {
                tiling: state.tiling,
            },
        }
    }

    fn request_decorations(&self, decorations: WindowDecorations) {
        let mut state = self.borrow_mut();
        state.decorations = decorations;
        match &state.role {
            WaylandWindowRole::Xdg {
                decoration: Some(decoration),
                ..
            } => {
                decoration.set_mode(decorations.to_xdg());
                update_window(state);
            }
            WaylandWindowRole::Layer { .. } => {
                update_window(state);
            }
            WaylandWindowRole::Xdg {
                decoration: None, ..
            } => {}
        }
    }

    fn window_controls(&self) -> WindowControls {
        self.borrow().window_controls
    }

    fn set_client_inset(&self, inset: Pixels) {
        let mut state = self.borrow_mut();
        if Some(inset) != state.client_inset {
            state.client_inset = Some(inset);
            update_window(state);
        }
    }

    fn update_ime_position(&self, bounds: Bounds<Pixels>) {
        let state = self.borrow();
        state.client.update_ime_position(bounds);
    }

    fn gpu_specs(&self) -> Option<GpuSpecs> {
        self.borrow().renderer.gpu_specs().into()
    }
}

fn sync_opaque_region(state: &WaylandWindowState) {
    // Note that rounded corners make this rectangle API hard to work with.
    // As this is common when using CSD, let's just disable this API.
    if state.background_appearance == WindowBackgroundAppearance::Opaque
        && state.decorations == WindowDecorations::Server
    {
        let inset = state.inset().0.round().max(0.0) as i32;
        let width = (state.bounds.size.width.0.round() as i32 - inset * 2).max(1);
        let height = (state.bounds.size.height.0.round() as i32 - inset * 2).max(1);
        let region = state
            .globals
            .compositor
            .create_region(&state.globals.qh, ());
        // wl_surface.set_opaque_region uses surface-local coordinates, never screen origin.
        region.add(inset, inset, width, height);
        state.surface.set_opaque_region(Some(&region));
        region.destroy();
    } else {
        state.surface.set_opaque_region(None);
    }
}

fn update_window(mut state: RefMut<WaylandWindowState>) {
    let opaque = !state.is_transparent();

    state.renderer.update_transparency(!opaque);
    sync_opaque_region(&state);

    if let Some(ref blur_manager) = state.globals.blur_manager {
        if state.background_appearance == WindowBackgroundAppearance::Blurred {
            if state.blur.is_none() {
                let blur = blur_manager.create(&state.surface, &state.globals.qh, ());
                state.blur = Some(blur);
            }
            state.blur.as_ref().unwrap().commit();
        } else {
            // It probably doesn't hurt to clear the blur for opaque windows
            blur_manager.unset(&state.surface);
            if let Some(b) = state.blur.take() {
                b.release()
            }
        }
    }
}

impl LayerShellLayer {
    fn to_wlr(self) -> zwlr_layer_shell_v1::Layer {
        match self {
            LayerShellLayer::Background => zwlr_layer_shell_v1::Layer::Background,
            LayerShellLayer::Bottom => zwlr_layer_shell_v1::Layer::Bottom,
            LayerShellLayer::Top => zwlr_layer_shell_v1::Layer::Top,
            LayerShellLayer::Overlay => zwlr_layer_shell_v1::Layer::Overlay,
        }
    }
}

impl LayerShellKeyboardInteractivity {
    fn to_wlr(self, version: u32) -> zwlr_layer_surface_v1::KeyboardInteractivity {
        match self {
            LayerShellKeyboardInteractivity::None => {
                zwlr_layer_surface_v1::KeyboardInteractivity::None
            }
            LayerShellKeyboardInteractivity::Exclusive => {
                zwlr_layer_surface_v1::KeyboardInteractivity::Exclusive
            }
            LayerShellKeyboardInteractivity::OnDemand => {
                if version >= 4 {
                    zwlr_layer_surface_v1::KeyboardInteractivity::OnDemand
                } else {
                    zwlr_layer_surface_v1::KeyboardInteractivity::Exclusive
                }
            }
        }
    }
}

impl LayerShellAnchor {
    fn to_wlr(self) -> zwlr_layer_surface_v1::Anchor {
        let mut anchor = zwlr_layer_surface_v1::Anchor::empty();
        if self.top {
            anchor |= zwlr_layer_surface_v1::Anchor::Top;
        }
        if self.bottom {
            anchor |= zwlr_layer_surface_v1::Anchor::Bottom;
        }
        if self.left {
            anchor |= zwlr_layer_surface_v1::Anchor::Left;
        }
        if self.right {
            anchor |= zwlr_layer_surface_v1::Anchor::Right;
        }
        anchor
    }
}

impl WindowDecorations {
    fn to_xdg(self) -> zxdg_toplevel_decoration_v1::Mode {
        match self {
            WindowDecorations::Client => zxdg_toplevel_decoration_v1::Mode::ClientSide,
            WindowDecorations::Server => zxdg_toplevel_decoration_v1::Mode::ServerSide,
        }
    }
}

impl ResizeEdge {
    fn to_xdg(self) -> xdg_toplevel::ResizeEdge {
        match self {
            ResizeEdge::Top => xdg_toplevel::ResizeEdge::Top,
            ResizeEdge::TopRight => xdg_toplevel::ResizeEdge::TopRight,
            ResizeEdge::Right => xdg_toplevel::ResizeEdge::Right,
            ResizeEdge::BottomRight => xdg_toplevel::ResizeEdge::BottomRight,
            ResizeEdge::Bottom => xdg_toplevel::ResizeEdge::Bottom,
            ResizeEdge::BottomLeft => xdg_toplevel::ResizeEdge::BottomLeft,
            ResizeEdge::Left => xdg_toplevel::ResizeEdge::Left,
            ResizeEdge::TopLeft => xdg_toplevel::ResizeEdge::TopLeft,
        }
    }
}

/// The configuration event is in terms of the window geometry, which we are constantly
/// updating to account for the client decorations. But that's not the area we want to render
/// to, due to our intrusize CSD. So, here we calculate the 'actual' size, by adding back in the insets
fn compute_outer_size(
    inset: Pixels,
    new_size: Option<Size<Pixels>>,
    tiling: Tiling,
) -> Option<Size<Pixels>> {
    new_size.map(|mut new_size| {
        if !tiling.top {
            new_size.height += inset;
        }
        if !tiling.bottom {
            new_size.height += inset;
        }
        if !tiling.left {
            new_size.width += inset;
        }
        if !tiling.right {
            new_size.width += inset;
        }

        new_size
    })
}

fn inset_by_tiling(mut bounds: Bounds<Pixels>, inset: Pixels, tiling: Tiling) -> Bounds<Pixels> {
    if !tiling.top {
        bounds.origin.y += inset;
        bounds.size.height -= inset;
    }
    if !tiling.bottom {
        bounds.size.height -= inset;
    }
    if !tiling.left {
        bounds.origin.x += inset;
        bounds.size.width -= inset;
    }
    if !tiling.right {
        bounds.size.width -= inset;
    }

    bounds
}
