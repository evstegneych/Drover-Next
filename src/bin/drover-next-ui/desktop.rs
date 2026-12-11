use super::{MAIN_WINDOW_TITLE, Panel, appearance, raster::Canvas, show_error};
use anyhow::Result;
use drover_next::locale::tr;
use egui::{Context, ViewportCommand, ViewportId};
use egui_winit::{State, accesskit_winit};
use std::time::{Duration, Instant};
use winit::{
    application::ApplicationHandler,
    dpi::{LogicalSize, PhysicalPosition},
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
    platform::windows::{CornerPreference, WindowAttributesExtWindows},
    window::{Window, WindowButtons, WindowId},
};

pub fn run() -> Result<()> {
    let event_loop = EventLoop::<Event>::with_user_event().build()?;
    let mut app = Desktop {
        events: event_loop.create_proxy(),
        main: None,
        diagnostic: None,
        panel: Panel::new(),
    };
    event_loop.run_app(&mut app)?;
    Ok(())
}

enum Event {
    Repaint(WindowId, Instant),
    Accessibility(accesskit_winit::Event),
}
impl From<accesskit_winit::Event> for Event {
    fn from(value: accesskit_winit::Event) -> Self {
        Self::Accessibility(value)
    }
}

struct View {
    window: Window,
    state: State,
    ctx: Context,
    canvas: Canvas,
    next: Option<Instant>,
    last: Instant,
    first: bool,
}

impl View {
    fn new(
        el: &ActiveEventLoop,
        events: EventLoopProxy<Event>,
        title: &str,
        dimensions: [f32; 2],
        parent: Option<&Window>,
    ) -> Result<Self> {
        let monitor = parent
            .and_then(|w| w.current_monitor())
            .or_else(|| el.primary_monitor());
        let zoom = monitor
            .as_ref()
            .map_or(1., |m| {
                let s = m.size().to_logical::<f32>(m.scale_factor());
                ((s.height - 72.) / dimensions[1])
                    .min((s.width - 20.) / dimensions[0])
                    .min(1.)
            })
            .max(0.5);
        let icon = appearance::app_icon();
        let size = LogicalSize::new(dimensions[0] * zoom, dimensions[1] * zoom);
        let mut attrs = Window::default_attributes()
            .with_title(title)
            .with_inner_size(size)
            .with_visible(false)
            .with_window_icon(Some(winit::window::Icon::from_rgba(
                icon.rgba,
                icon.width,
                icon.height,
            )?))
            .with_decorations(false)
            .with_resizable(false)
            .with_undecorated_shadow(true)
            .with_corner_preference(CornerPreference::Round)
            .with_enabled_buttons(WindowButtons::CLOSE | WindowButtons::MINIMIZE);
        if let Some(monitor) = monitor {
            let outer = monitor.size();
            let origin = monitor.position();
            let inner = size.to_physical::<i32>(monitor.scale_factor());
            let mut x = origin.x + (outer.width as i32 - inner.width) / 2;
            let mut y = origin.y + (outer.height as i32 - inner.height) / 2;
            if let Some(w) = parent
                && let Ok(pos) = w.outer_position()
            {
                let right = pos.x + w.outer_size().width as i32 + 12;
                if right + inner.width <= origin.x + outer.width as i32 {
                    x = right;
                } else if pos.x - 12 - inner.width >= origin.x {
                    x = pos.x - 12 - inner.width;
                } else {
                    x += 24;
                }
                y = pos
                    .y
                    .min(origin.y + outer.height as i32 - inner.height - 55)
                    .max(origin.y);
            }
            attrs = attrs.with_position(PhysicalPosition::new(x, y));
        }
        let window = el.create_window(attrs)?;
        let ctx = Context::default();
        appearance::set_fonts(&ctx);
        ctx.options_mut(|o| {
            o.zoom_with_keyboard = false;
            o.zoom_factor = zoom;
        });
        let mut state = State::new(
            ctx.clone(),
            ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            window.theme(),
            None,
        );
        state.init_accesskit(el, &window, events.clone());
        let id = window.id();
        ctx.set_request_repaint_callback(move |request| {
            if let Some(time) = Instant::now().checked_add(request.delay) {
                let _ = events.send_event(Event::Repaint(id, time));
            }
        });
        let now = Instant::now();
        window.set_visible(true);
        window.request_redraw();
        Ok(Self {
            window,
            state,
            ctx,
            canvas: Canvas::default(),
            next: Some(now),
            last: now,
            first: true,
        })
    }

    fn schedule(&mut self, time: Instant) {
        let time = time.max(self.last + Duration::from_millis(16));
        self.next = Some(self.next.map_or(time, |n| n.min(time)));
    }

    fn paint(&mut self, mut draw: impl FnMut(&Context)) -> bool {
        self.next = None;
        self.last = Instant::now();
        let size = self.window.inner_size();
        if self.window.is_minimized() == Some(true) || size.width == 0 || size.height == 0 {
            return true;
        }
        let mut input = self.state.take_egui_input(&self.window);
        let info = input.viewports.entry(ViewportId::ROOT).or_default();
        egui_winit::update_viewport_info(info, &self.ctx, &self.window, self.first);
        let mut output = self.ctx.run(input, |ctx| draw(ctx));
        self.state
            .handle_platform_output(&self.window, output.platform_output);
        if let Some(viewport) = output.viewport_output.remove(&ViewportId::ROOT) {
            for command in viewport.commands {
                match command {
                    ViewportCommand::Close => return false,
                    ViewportCommand::StartDrag => {
                        let _ = self.window.drag_window();
                    }
                    ViewportCommand::Minimized(value) => self.window.set_minimized(value),
                    _ => {}
                }
            }
            if let Some(when) = Instant::now().checked_add(viewport.repaint_delay) {
                self.schedule(when);
            }
        }
        self.canvas.render(
            &self.ctx,
            output.shapes,
            output.textures_delta,
            output.pixels_per_point,
            size.width as usize,
            size.height as usize,
        );
        self.canvas.present(&self.window);
        if self.first {
            self.first = false;

            self.window.focus_window();
        }
        true
    }
}

struct Desktop {
    events: EventLoopProxy<Event>,
    main: Option<View>,
    diagnostic: Option<View>,
    panel: Panel,
}

impl Desktop {
    fn view(&mut self, id: WindowId) -> Option<&mut View> {
        self.main
            .iter_mut()
            .chain(self.diagnostic.iter_mut())
            .find(|v| v.window.id() == id)
    }
    fn close(&mut self, el: &ActiveEventLoop, id: WindowId) {
        if self.main.as_ref().is_some_and(|v| v.window.id() == id) {
            if self.panel.job.is_none() {
                el.exit();
            }
        } else {
            self.diagnostic = None;
            self.panel.diagnostics = None;
        }
    }

    fn repaint(&mut self, el: &ActiveEventLoop, id: WindowId) {
        let Some(main) = &mut self.main else { return };
        if main.window.id() == id {
            let lang = self.panel.language;
            let theme = self.panel.light();
            if !main.paint(|ctx| self.panel.draw(ctx)) {
                self.close(el, id);
                return;
            }
            if (theme != self.panel.light() || lang != self.panel.language)
                && let Some(view) = &self.diagnostic
            {
                view.window
                    .set_title(tr("Диагностика — Drover Next", "Diagnostics — Drover Next"));
                view.window.request_redraw();
            }
            if self.panel.diagnostics.is_none() {
                self.diagnostic = None;
            }
            if self.panel.open_diagnostics {
                self.panel.open_diagnostics = false;
                if self.diagnostic.is_none() {
                    match View::new(
                        el,
                        self.events.clone(),
                        tr("Диагностика — Drover Next", "Diagnostics — Drover Next"),
                        super::diagnostic_window::SIZE,
                        Some(&main.window),
                    ) {
                        Ok(view) => self.diagnostic = Some(view),
                        Err(error) => {
                            show_error(&error.to_string());
                            self.panel.diagnostics = None;
                        }
                    }
                }
                if let Some(view) = &self.diagnostic {
                    view.window.set_minimized(false);
                    view.window.focus_window();
                    view.window.request_redraw();
                }
            }
        } else if let Some(view) = &mut self.diagnostic {
            let paint = self.panel.paint();
            if let Some(diagnostics) = &mut self.panel.diagnostics
                && !view.paint(|ctx| diagnostics.draw(ctx, paint, &mut self.panel.journal))
            {
                self.close(el, id);
            }
        }
    }
}

impl ApplicationHandler<Event> for Desktop {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.main.is_none() {
            match View::new(
                el,
                self.events.clone(),
                MAIN_WINDOW_TITLE,
                super::SIZE,
                None,
            ) {
                Ok(view) => self.main = Some(view),
                Err(error) => {
                    show_error(&error.to_string());
                    el.exit();
                }
            }
        }
    }
    fn window_event(&mut self, el: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(view) = self.view(id) else {
            return;
        };
        let response = view.state.on_window_event(&view.window, &event);
        match event {
            WindowEvent::CloseRequested => self.close(el, id),
            WindowEvent::RedrawRequested => self.repaint(el, id),
            WindowEvent::Focused(true) | WindowEvent::Resized(_) => view.window.request_redraw(),
            WindowEvent::Moved(_) => {}
            _ if response.repaint => view.schedule(Instant::now()),
            _ => {}
        }
    }
    fn user_event(&mut self, _: &ActiveEventLoop, event: Event) {
        match event {
            Event::Repaint(id, when) => {
                if let Some(view) = self.view(id) {
                    view.schedule(when);
                }
            }
            Event::Accessibility(event) => {
                let Some(view) = self.view(event.window_id) else {
                    return;
                };
                match event.window_event {
                    accesskit_winit::WindowEvent::InitialTreeRequested => {
                        view.ctx.enable_accesskit()
                    }
                    accesskit_winit::WindowEvent::ActionRequested(req) => {
                        view.state.on_accesskit_action_request(req)
                    }
                    accesskit_winit::WindowEvent::AccessibilityDeactivated => {
                        view.ctx.disable_accesskit()
                    }
                }
                view.window.request_redraw();
            }
        }
    }
    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        let mut next = None;
        let now = Instant::now();
        for view in self.main.iter_mut().chain(self.diagnostic.iter_mut()) {
            if let Some(time) = view.next {
                if time <= now {
                    view.next = None;
                    if view.window.is_minimized() != Some(true) {
                        view.window.request_redraw();
                    }
                } else {
                    next = Some(next.map_or(time, |n: Instant| n.min(time)));
                }
            }
        }
        el.set_control_flow(next.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }
}
