//! Linux window shell: winit (Wayland or X11) + mantle-renderer on Vulkan.
//! Provides the address bar, back/forward/reload, scrolling, pointer and
//! keyboard input, and frame pumping for mantle-native. Network fetches run
//! on worker threads and are delivered back to the owner thread.
use crate::net::{Client, Fetched};
use crate::page::Page;
use crate::paint::{Focus, Painter, boxed, command, submit};
use crate::policy;
use crate::scene::Rect;
use crate::text::{Align, TextSpec, with_text};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{CursorIcon, Window, WindowId};

/// Height of the browser chrome in CSS pixels.
pub const TOOLBAR: f32 = 44.0;
const LINE_SCROLL: f32 = 48.0;

enum UserEvent {
    Fetched(u64, Result<Fetched, String>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChromeHit {
    Back,
    Forward,
    Reload,
    Address,
}

struct App {
    page: Page,
    client: Client,
    proxy: EventLoopProxy<UserEvent>,
    initial: String,
    size: (f32, f32),
    window: Option<Arc<Window>>,
    renderer: *mut c_void,
    painter: Option<Painter>,
    error: Option<String>,
    seen_generation: u64,
    scroll: f32,
    cursor: (f32, f32),
    modifiers: ModifiersState,
    focus: Option<u64>,
    focus_value: Option<String>,
    address_edit: Option<String>,
    address_replace: bool,
    dirty: bool,
    wake_at: Option<Instant>,
    fetching: bool,
}

impl App {
    fn scale(&self) -> f32 {
        self.window
            .as_ref()
            .map_or(1.0, |w| w.scale_factor() as f32)
            .clamp(0.5, 4.0)
    }
    fn logical_size(&self) -> (f32, f32) {
        match &self.window {
            Some(window) => {
                let size = window.inner_size();
                let scale = self.scale();
                (size.width as f32 / scale, size.height as f32 / scale)
            }
            None => self.size,
        }
    }
    fn page_height(&self) -> f32 {
        (self.logical_size().1 - TOOLBAR).max(1.0)
    }
    fn max_scroll(&self) -> f32 {
        let content = self.page.scene().map_or(0.0, |s| s.content_height);
        (content - self.page_height()).max(0.0)
    }
    fn scroll_by(&mut self, delta: f32) {
        let next = (self.scroll + delta).clamp(0.0, self.max_scroll());
        if next != self.scroll {
            self.scroll = next;
            self.request_redraw();
        }
    }
    fn request_redraw(&self) {
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    fn navigate(&mut self, address: &str) {
        self.page
            .navigate(&policy::normalize_address(address), true);
        self.dirty = true;
    }

    /// Reset per-document UI state after any navigation (including links).
    fn observe_navigation(&mut self) {
        if self.page_generation() != self.seen_generation {
            self.seen_generation = self.page_generation();
            self.scroll = 0.0;
            self.focus = None;
            self.focus_value = None;
            if let Some(painter) = &mut self.painter {
                painter.clear();
            }
            self.fetching = false;
            self.request_redraw();
        }
    }
    fn page_generation(&self) -> u64 {
        self.page.generation()
    }

    fn dispatch_jobs(&mut self) {
        if self.fetching {
            return;
        }
        if let Some(job) = self.page.take_job() {
            if job.url.scheme() == "mantle" {
                let result = self.client.execute(&job, self.page.fixtures());
                self.page.complete(job.token, result);
                self.dirty = true;
                return;
            }
            self.fetching = true;
            let client = self.client.clone();
            let fixtures = self.page.fixtures().to_path_buf();
            let proxy = self.proxy.clone();
            std::thread::spawn(move || {
                let result = client.execute(&job, &fixtures);
                let _ = proxy.send_event(UserEvent::Fetched(job.token, result));
            });
        }
    }

    /// Run fetches, script and layout; schedule the next wake.
    fn pump(&mut self) {
        self.observe_navigation();
        let (width, _) = self.logical_size();
        self.page.set_viewport(width, self.page_height());
        if let Some(monitor) = self.window.as_ref().and_then(|w| w.current_monitor()) {
            let scale = monitor.scale_factor();
            let size = monitor.size();
            self.page.set_screen(
                size.width as f64 / scale,
                size.height as f64 / scale,
                scale.clamp(0.25, 8.0),
            );
        }
        for _ in 0..64 {
            self.dirty = false;
            self.dispatch_jobs();
            let before = self.page.scene_serial();
            self.page.frame();
            self.observe_navigation();
            if self.page.scene_serial() != before {
                self.scroll = self.scroll.min(self.max_scroll());
                if let (Some(window), Some(scene)) = (&self.window, self.page.scene()) {
                    window.set_title(&if scene.title.is_empty() {
                        "Mantle".to_string()
                    } else {
                        format!("{} — Mantle", scene.title)
                    });
                }
                self.request_redraw();
            }
            self.dispatch_jobs();
            if !(self.dirty || self.page.runtime_state() == "runnable") {
                break;
            }
        }
        if std::env::var_os("MANTLE_TRACE").is_some() {
            eprintln!(
                "pump gen={} state={} job={} loading={} fetching={} scene={} wake={:?}",
                self.page.generation(),
                self.page.runtime_state(),
                self.page.has_job(),
                self.page.is_loading(),
                self.fetching,
                self.page.scene().is_some(),
                self.page.next_wake_ms()
            );
        }
        self.wake_at = self
            .page
            .next_wake_ms()
            .filter(|ms| ms.is_finite() && *ms >= 0.0)
            .map(|ms| Instant::now() + Duration::from_secs_f64(ms.min(60_000.0) / 1000.0))
            .or_else(|| {
                self.page
                    .native_work_active()
                    .then(|| Instant::now() + Duration::from_millis(16))
            });
        self.request_redraw();
    }

    fn chrome_hit(&self, x: f32, y: f32) -> Option<ChromeHit> {
        if !(0.0..TOOLBAR).contains(&y) {
            return None;
        }
        let width = self.logical_size().0;
        match x {
            x if (8.0..40.0).contains(&x) => Some(ChromeHit::Back),
            x if (44.0..76.0).contains(&x) => Some(ChromeHit::Forward),
            x if (80.0..112.0).contains(&x) => Some(ChromeHit::Reload),
            x if x >= 120.0 && x < width - 8.0 => Some(ChromeHit::Address),
            _ => None,
        }
    }

    fn click(&mut self) {
        let (x, y) = self.cursor;
        if let Some(hit) = self.chrome_hit(x, y) {
            match hit {
                ChromeHit::Back => {
                    self.page.back();
                }
                ChromeHit::Forward => {
                    self.page.forward();
                }
                ChromeHit::Reload => self.page.reload(),
                ChromeHit::Address => {
                    self.address_edit = Some(self.page.address().to_string());
                    self.address_replace = true;
                    self.focus = None;
                }
            }
            self.dirty = true;
            self.request_redraw();
            return;
        }
        self.address_edit = None;
        let point = (x, y - TOOLBAR + self.scroll);
        let target = self
            .page
            .scene()
            .and_then(|scene| scene.hit_test(point.0, point.1))
            .cloned();
        match target {
            Some(item) if item.kind == "input" => {
                if self.focus != Some(item.id) {
                    self.focus = Some(item.id);
                    self.focus_value = Some(item.text.clone());
                }
            }
            Some(item) => {
                self.focus = Some(item.id);
                self.focus_value = None;
                self.page.activate(&item);
            }
            None => {
                self.focus = None;
                self.focus_value = None;
            }
        }
        self.dirty = true;
        self.request_redraw();
    }

    fn cycle_focus(&mut self, backwards: bool) {
        let Some(scene) = self.page.scene() else {
            return;
        };
        let actions: Vec<_> = scene
            .items
            .iter()
            .filter(|item| item.is_action() && !item.disabled)
            .collect();
        if actions.is_empty() {
            return;
        }
        let current = self
            .focus
            .and_then(|id| actions.iter().position(|item| item.id == id));
        let next = match (current, backwards) {
            (None, false) => 0,
            (None, true) => actions.len() - 1,
            (Some(i), false) => (i + 1) % actions.len(),
            (Some(i), true) => (i + actions.len() - 1) % actions.len(),
        };
        let item = actions[next].clone();
        self.focus = Some(item.id);
        self.focus_value = (item.kind == "input").then(|| item.text.clone());
        let page_height = self.page_height();
        if item.y < self.scroll || item.y + item.height > self.scroll + page_height {
            self.scroll = (item.y - 16.0).clamp(0.0, self.max_scroll());
        }
        self.request_redraw();
    }

    fn key(&mut self, event_loop: &ActiveEventLoop, event: KeyEvent) {
        if event.state != ElementState::Pressed {
            return;
        }
        let control = self.modifiers.control_key();
        let alt = self.modifiers.alt_key();
        let shift = self.modifiers.shift_key();
        // Global shortcuts.
        match &event.logical_key {
            Key::Character(c) if control && c.eq_ignore_ascii_case("q") => {
                event_loop.exit();
                return;
            }
            Key::Character(c) if control && c.eq_ignore_ascii_case("l") => {
                self.address_edit = Some(self.page.address().to_string());
                self.address_replace = true;
                self.request_redraw();
                return;
            }
            Key::Character(c) if control && c.eq_ignore_ascii_case("r") => {
                self.page.reload();
                self.dirty = true;
                return;
            }
            Key::Named(NamedKey::F5) => {
                self.page.reload();
                self.dirty = true;
                return;
            }
            Key::Named(NamedKey::ArrowLeft) if alt => {
                self.page.back();
                self.dirty = true;
                return;
            }
            Key::Named(NamedKey::ArrowRight) if alt => {
                self.page.forward();
                self.dirty = true;
                return;
            }
            Key::Named(NamedKey::BrowserBack) => {
                self.page.back();
                self.dirty = true;
                return;
            }
            Key::Named(NamedKey::BrowserForward) => {
                self.page.forward();
                self.dirty = true;
                return;
            }
            _ => {}
        }
        // Address bar editing.
        if let Some(edit) = &mut self.address_edit {
            match &event.logical_key {
                Key::Named(NamedKey::Enter) => {
                    let address = edit.clone();
                    self.address_edit = None;
                    self.navigate(&address);
                }
                Key::Named(NamedKey::Escape) => self.address_edit = None,
                Key::Named(NamedKey::Backspace) => {
                    if self.address_replace {
                        edit.clear();
                    } else {
                        edit.pop();
                    }
                    self.address_replace = false;
                }
                Key::Character(c) if control && c.eq_ignore_ascii_case("a") => {
                    self.address_replace = true;
                }
                _ if !control => {
                    if let Some(text) = event
                        .text
                        .as_ref()
                        .filter(|t| !t.chars().any(char::is_control))
                    {
                        if self.address_replace {
                            edit.clear();
                        }
                        self.address_replace = false;
                        if edit.len() + text.len() <= 8192 {
                            edit.push_str(text);
                        }
                    }
                }
                _ => {}
            }
            self.request_redraw();
            return;
        }
        if let Key::Named(NamedKey::Tab) = event.logical_key {
            self.cycle_focus(shift);
            return;
        }
        // Focused page control.
        let focused = self.focus.and_then(|id| {
            self.page
                .scene()
                .and_then(|scene| scene.items.iter().find(|item| item.id == id).cloned())
        });
        if let Some(item) = focused {
            if item.kind == "input" {
                let editable = !item.read_only && !item.disabled;
                let mut value = self
                    .focus_value
                    .clone()
                    .unwrap_or_else(|| item.text.clone());
                let mut changed = false;
                match &event.logical_key {
                    Key::Named(NamedKey::Escape) => {
                        self.focus = None;
                        self.focus_value = None;
                        self.request_redraw();
                        return;
                    }
                    Key::Named(NamedKey::Backspace) if editable => {
                        changed = value.pop().is_some();
                    }
                    Key::Named(NamedKey::Enter) => {
                        self.page.event(item.id, "keydown", "", "Enter");
                        self.page.event(item.id, "change", &value, "");
                    }
                    Key::Named(named @ (NamedKey::ArrowUp | NamedKey::ArrowDown)) => {
                        let key = if *named == NamedKey::ArrowUp {
                            "ArrowUp"
                        } else {
                            "ArrowDown"
                        };
                        self.page.event(item.id, "keydown", "", key);
                    }
                    _ if editable && !control => {
                        if let Some(text) = event
                            .text
                            .as_ref()
                            .filter(|t| !t.chars().any(char::is_control))
                        {
                            let candidate = format!("{value}{text}");
                            let candidate = crate::policy_input(&candidate, item.input_type());
                            if candidate.len() <= 8192 {
                                value = candidate;
                                changed = true;
                            }
                        }
                    }
                    _ => {}
                }
                if changed {
                    self.page.event(item.id, "input", &value, "");
                    self.focus_value = Some(value);
                }
                self.dirty = true;
                self.request_redraw();
                return;
            }
            if matches!(
                event.logical_key,
                Key::Named(NamedKey::Enter | NamedKey::Space)
            ) {
                self.page.activate(&item);
                self.dirty = true;
                return;
            }
            if let Key::Named(NamedKey::Escape) = event.logical_key {
                self.focus = None;
                self.request_redraw();
                return;
            }
        }
        // Page scrolling.
        let page = self.page_height();
        match event.logical_key {
            Key::Named(NamedKey::ArrowDown) => self.scroll_by(LINE_SCROLL),
            Key::Named(NamedKey::ArrowUp) => self.scroll_by(-LINE_SCROLL),
            Key::Named(NamedKey::PageDown) | Key::Named(NamedKey::Space) if !shift => {
                self.scroll_by(page * 0.9)
            }
            Key::Named(NamedKey::Space) => self.scroll_by(-page * 0.9),
            Key::Named(NamedKey::PageUp) => self.scroll_by(-page * 0.9),
            Key::Named(NamedKey::Home) => self.scroll_by(-self.scroll),
            Key::Named(NamedKey::End) => self.scroll_by(self.max_scroll()),
            Key::Named(NamedKey::Backspace) => {
                self.page.back();
                self.dirty = true;
            }
            _ => {}
        }
    }

    fn draw(&mut self) -> Result<(), String> {
        if self.renderer.is_null() {
            return Ok(());
        }
        let scale = self.scale();
        let (width, height) = self.logical_size();
        if width < 1.0 || height < 1.0 {
            return Ok(());
        }
        let page_height = self.page_height();
        let top = self.scroll - TOOLBAR;
        let hovering_chrome = self.chrome_hit(self.cursor.0, self.cursor.1).is_some();
        let viewport = Rect::new(0.0, self.scroll, width, page_height);
        let Some(painter) = self.painter.as_mut() else {
            return Ok(());
        };
        let mut commands = vec![command(viewport, viewport, [1.0; 4])];
        if let Some(scene) = self.page.scene() {
            let focus = Focus {
                node: self.focus,
                value: self.focus_value.clone(),
                caret_visible: true,
            };
            painter.scene(
                scene,
                self.page.images(),
                viewport,
                scale,
                &focus,
                &mut commands,
            )?;
        }
        // Chrome, drawn in document coordinates just above the page viewport.
        let at = |x: f32, y: f32, w: f32, h: f32| Rect::new(x, top + y, w, h);
        let bar = at(0.0, 0.0, width, TOOLBAR);
        commands.push(command(bar, bar, [0.96, 0.96, 0.97, 1.0]));
        commands.push(command(
            at(0.0, TOOLBAR - 1.0, width, 1.0),
            bar,
            [0.82, 0.83, 0.85, 1.0],
        ));
        let mut label = TextSpec::new(18.0);
        label.align = Align::Center;
        label.families = vec!["sans-serif".into()];
        let history = self.page.history();
        for (x, glyph, enabled) in [
            (8.0, "←", history.can_go_back()),
            (44.0, "→", history.can_go_forward()),
            (80.0, "↻", true),
        ] {
            let button = at(x, 6.0, 32.0, 32.0);
            if hovering_chrome && button.contains(self.cursor.0, self.cursor.1 + top) && enabled {
                commands.push(boxed(
                    button,
                    bar,
                    [0.88, 0.89, 0.91, 1.0],
                    [0.0; 4],
                    0.0,
                    6.0,
                ));
            }
            let color = if enabled {
                [0.15, 0.16, 0.18, 1.0]
            } else {
                [0.7, 0.7, 0.72, 1.0]
            };
            painter.text(
                glyph,
                &label,
                at(x, 10.0, 32.0, 24.0),
                bar,
                color,
                scale,
                true,
                &mut commands,
            )?;
        }
        let field = at(120.0, 7.0, (width - 128.0).max(40.0), 30.0);
        let editing = self.address_edit.is_some();
        commands.push(boxed(
            field,
            bar,
            [1.0; 4],
            if editing {
                [0.24, 0.52, 0.94, 1.0]
            } else {
                [0.78, 0.79, 0.82, 1.0]
            },
            if editing { 2.0 } else { 1.0 },
            8.0,
        ));
        let mut address = TextSpec::new(14.0);
        address.families = vec!["sans-serif".into()];
        let shown = self
            .address_edit
            .clone()
            .unwrap_or_else(|| self.page.address().to_string());
        let status = if self.page.is_loading() {
            "Loading…".to_string()
        } else {
            self.page.status().map(str::to_string).unwrap_or_default()
        };
        let status_width = if status.is_empty() || editing {
            0.0
        } else {
            with_text(|t| t.measure(&status, &address, 400.0).0).min(field.width * 0.4) + 12.0
        };
        let text_box = Rect::new(
            field.x + 10.0,
            field.y + 6.0,
            (field.width - 20.0 - status_width).max(10.0),
            18.0,
        );
        let text_clip = text_box.intersection(&bar);
        painter.text(
            &shown,
            &address,
            text_box,
            text_clip,
            [0.1, 0.1, 0.12, 1.0],
            scale,
            true,
            &mut commands,
        )?;
        if editing {
            let caret = with_text(|t| t.measure(&shown, &address, f32::INFINITY).0);
            if self.address_replace && !shown.is_empty() {
                let selection = Rect::new(text_box.x, text_box.y, caret.min(text_box.width), 18.0);
                commands.insert(
                    commands.len() - 1,
                    command(selection, text_clip, [0.35, 0.65, 1.0, 0.35]),
                );
            }
            commands.push(command(
                Rect::new(
                    text_box.x + caret.min(text_box.width - 1.0),
                    text_box.y,
                    1.5,
                    18.0,
                ),
                bar,
                [0.1, 0.1, 0.12, 1.0],
            ));
        } else if status_width > 0.0 {
            let mut small = address.clone();
            small.size = 12.0;
            small.align = Align::Right;
            let status_box = Rect::new(
                field.max_x() - status_width - 4.0,
                field.y + 8.0,
                status_width - 6.0,
                16.0,
            );
            painter.text(
                &status,
                &small,
                status_box,
                status_box.intersection(&bar),
                [0.45, 0.45, 0.48, 1.0],
                scale,
                true,
                &mut commands,
            )?;
        }
        let result = submit(self.renderer, &commands, width, height, scale, 0.0, top);
        painter.end_frame();
        result.map(|_| ())
    }

    fn update_cursor(&self) {
        let Some(window) = &self.window else { return };
        let (x, y) = self.cursor;
        let icon = if let Some(hit) = self.chrome_hit(x, y) {
            if hit == ChromeHit::Address {
                CursorIcon::Text
            } else {
                CursorIcon::Pointer
            }
        } else {
            match self
                .page
                .scene()
                .and_then(|scene| scene.hit_test(x, y - TOOLBAR + self.scroll))
            {
                Some(item) if item.kind == "input" => CursorIcon::Text,
                Some(item) if !item.disabled => CursorIcon::Pointer,
                _ => CursorIcon::Default,
            }
        };
        window.set_cursor(icon);
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attributes = Window::default_attributes()
            .with_title("Mantle")
            .with_inner_size(LogicalSize::new(
                self.size.0 as f64,
                (self.size.1 + TOOLBAR) as f64,
            ))
            .with_min_inner_size(LogicalSize::new(320.0, 240.0));
        let window = match event_loop.create_window(attributes) {
            Ok(window) => Arc::new(window),
            Err(error) => {
                self.error = Some(format!("could not open a window: {error}"));
                event_loop.exit();
                return;
            }
        };
        let handles = window
            .display_handle()
            .and_then(|d| window.window_handle().map(|w| (d.as_raw(), w.as_raw())));
        let (display, handle) = match handles {
            Ok(handles) => handles,
            Err(error) => {
                self.error = Some(format!("window handles unavailable: {error}"));
                event_loop.exit();
                return;
            }
        };
        // SAFETY: the window (and its display connection) is kept alive in
        // self.window until the renderer is destroyed in Drop.
        let renderer = unsafe { mantle_renderer::mantle_renderer_create_window(display, handle) };
        if renderer.is_null() {
            self.error = Some(format!(
                "Vulkan renderer unavailable: {}",
                crate::paint::renderer_error(renderer)
            ));
            event_loop.exit();
            return;
        }
        self.renderer = renderer;
        self.painter = Some(Painter::new(renderer));
        self.window = Some(window);
        let initial = self.initial.clone();
        self.page.navigate(&initial, true);
        self.pump();
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Fetched(token, result) => {
                self.fetching = false;
                self.page.complete(token, result);
                self.dirty = true;
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                self.dirty = true;
                self.request_redraw();
            }
            WindowEvent::RedrawRequested => {
                if let Err(error) = self.draw() {
                    eprintln!("mantle: render failed: {error}");
                }
            }
            WindowEvent::ModifiersChanged(modifiers) => self.modifiers = modifiers.state(),
            WindowEvent::CursorMoved { position, .. } => {
                let scale = self.scale();
                self.cursor = (position.x as f32 / scale, position.y as f32 / scale);
                self.update_cursor();
                if self.cursor.1 < TOOLBAR {
                    self.request_redraw();
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => self.click(),
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Back,
                ..
            } => {
                self.page.back();
                self.dirty = true;
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Forward,
                ..
            } => {
                self.page.forward();
                self.dirty = true;
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let dy = match delta {
                    MouseScrollDelta::LineDelta(_, y) => -y * LINE_SCROLL,
                    MouseScrollDelta::PixelDelta(p) => -(p.y as f32) / self.scale(),
                };
                self.scroll_by(dy);
            }
            WindowEvent::KeyboardInput { event, .. } => self.key(event_loop, event),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let due = self.wake_at.is_some_and(|at| Instant::now() >= at);
        if self.dirty || due || self.page.runtime_state() == "runnable" || self.page.has_job() {
            self.pump();
        }
        if self.page.runtime_state() == "runnable" || (self.page.has_job() && !self.fetching) {
            event_loop.set_control_flow(ControlFlow::Poll);
        } else if let Some(at) = self.wake_at {
            event_loop.set_control_flow(ControlFlow::WaitUntil(at));
        } else {
            event_loop.set_control_flow(ControlFlow::Wait);
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        // Textures and the renderer go before the window they present to.
        self.painter = None;
        if !self.renderer.is_null() {
            // SAFETY: created in resumed; not used after this point.
            unsafe { mantle_renderer::mantle_renderer_destroy(self.renderer) };
            self.renderer = std::ptr::null_mut();
        }
        self.window = None;
    }
}

/// Open the window and run until it closes.
pub fn run(
    address: &str,
    force_x11: bool,
    fixtures: PathBuf,
    width: f32,
    height: f32,
) -> Result<(), String> {
    let mut builder = EventLoop::<UserEvent>::with_user_event();
    if force_x11 {
        // XWayland path for Wayland sessions whose compositor or driver cannot
        // import the Vulkan swapchain's dmabufs.
        winit::platform::x11::EventLoopBuilderExtX11::with_x11(&mut builder);
    }
    let event_loop = builder.build().map_err(|e| {
        if force_x11 {
            format!("no X11 display available ({e}); --x11 needs DISPLAY set")
        } else {
            format!("no display available ({e}); is WAYLAND_DISPLAY or DISPLAY set?")
        }
    })?;
    let mut app = App {
        page: Page::new(fixtures),
        client: Client::new(),
        proxy: event_loop.create_proxy(),
        initial: address.to_string(),
        size: (width, height),
        window: None,
        renderer: std::ptr::null_mut(),
        painter: None,
        error: None,
        seen_generation: 0,
        scroll: 0.0,
        cursor: (-1.0, -1.0),
        modifiers: ModifiersState::empty(),
        focus: None,
        focus_value: None,
        address_edit: None,
        address_replace: false,
        dirty: false,
        wake_at: None,
        fetching: false,
    };
    event_loop.run_app(&mut app).map_err(|e| e.to_string())?;
    match app.error.take() {
        Some(error) => Err(error),
        None => Ok(()),
    }
}
