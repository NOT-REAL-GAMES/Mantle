//! Linux window shell: winit (Wayland or X11) + mantle-renderer on Vulkan.
//! Provides the address bar, back/forward/reload, scrolling, pointer and
//! keyboard input, and frame pumping for mantle-native. Network fetches run
//! on worker threads and are delivered back to the owner thread.
use crate::animation::AnimationClock;
use crate::clipboard::Clipboard;
use crate::editor::LineEditor;
use crate::net::{Client, Fetched};
use crate::page::Page;
use crate::paint::{Focus, Painter, WeightSampler, boxed, command, submit, submit_if_changed};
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
    /// Address bar editor while the bar has keyboard focus.
    address: Option<LineEditor>,
    clipboard: Clipboard,
    /// Primary button held (drag selection in the address bar).
    pressed: bool,
    /// Window has keyboard focus and is not occluded.
    focused: bool,
    occluded: bool,
    /// Active effect clock for css.time() weights.
    clock: AnimationClock,
    /// Next 240 Hz effect state while animated weights are visible.
    animation_at: Option<Instant>,
    /// The pending redraw only advances the effect clock.
    animation_only: bool,
    /// Consecutive frames held back waiting for layout before spatial paint.
    spatial_waits: u8,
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
    /// Address text box in window coordinates (CSS pixels).
    fn address_box(&self) -> Rect {
        let width = self.logical_size().0;
        let field_width = (width - 128.0).max(40.0);
        Rect::new(130.0, 13.0, (field_width - 20.0).max(10.0), 18.0)
    }
    /// Caret index under a window x in the address bar.
    fn address_index(&self, x: f32) -> usize {
        let Some(editor) = &self.address else {
            return 0;
        };
        let stops = with_text(|t| t.caret_stops(editor.text(), &address_spec()));
        editor.index_at(&stops, x - self.address_box().x)
    }
    fn address_scroll_to_caret(&mut self) {
        let width = self.address_box().width;
        if let Some(editor) = &mut self.address {
            let stops = with_text(|t| t.caret_stops(editor.text(), &address_spec()));
            editor.ensure_visible(&stops, width);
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
            self.clock.reset();
            self.animation_at = None;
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
                    // Focus keeps any in-progress text; the press places the
                    // caret (Shift extends; double/triple select more).
                    if self.address.is_none() {
                        self.address = Some(LineEditor::new(self.page.address()));
                    }
                    let index = self.address_index(x);
                    let shift = self.modifiers.shift_key();
                    if let Some(editor) = &mut self.address {
                        editor.press(index, x, y, Instant::now(), shift);
                    }
                    self.address_scroll_to_caret();
                    self.focus = None;
                }
            }
            self.dirty = true;
            self.request_redraw();
            return;
        }
        self.address = None;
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
                let mut editor = LineEditor::new(self.page.address());
                editor.select_all();
                self.address = Some(editor);
                self.focus = None;
                self.address_scroll_to_caret();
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
        if self.address.is_some() {
            self.address_key(&event, control, shift);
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

    fn address_key(&mut self, event: &KeyEvent, control: bool, shift: bool) {
        let Some(editor) = &mut self.address else {
            return;
        };
        match &event.logical_key {
            Key::Named(NamedKey::Enter) => {
                let address = editor.text().to_string();
                self.address = None;
                self.navigate(&address);
                self.request_redraw();
                return;
            }
            Key::Named(NamedKey::Escape) => {
                // Cancel: the bar shows the page address again.
                self.address = None;
                self.request_redraw();
                return;
            }
            Key::Named(NamedKey::Backspace) => {
                editor.backspace(control);
            }
            Key::Named(NamedKey::Delete) => {
                editor.delete(control);
            }
            Key::Named(NamedKey::ArrowLeft) => editor.move_left(shift, control),
            Key::Named(NamedKey::ArrowRight) => editor.move_right(shift, control),
            Key::Named(NamedKey::Home) => editor.home(shift),
            Key::Named(NamedKey::End) => editor.end(shift),
            Key::Character(c) if control && c.eq_ignore_ascii_case("a") => editor.select_all(),
            Key::Character(c) if control && c.eq_ignore_ascii_case("c") => {
                if let Some(text) = editor.selected_text() {
                    let text = text.to_string();
                    self.clipboard.set(&text);
                }
            }
            Key::Character(c) if control && c.eq_ignore_ascii_case("x") => {
                if let Some(text) = editor.cut() {
                    self.clipboard.set(&text);
                }
            }
            Key::Character(c) if control && c.eq_ignore_ascii_case("v") => {
                if let Some(text) = self.clipboard.get() {
                    editor.insert(&text);
                }
            }
            _ if !control => {
                if let Some(text) = event
                    .text
                    .as_ref()
                    .filter(|t| !t.chars().any(char::is_control))
                {
                    editor.insert(text);
                }
            }
            _ => {}
        }
        self.address_scroll_to_caret();
        self.request_redraw();
    }

    /// Whether animated weight text is on screen in an active window.
    fn animation_visible(&self, viewport: Rect) -> bool {
        self.focused
            && !self.occluded
            && self.page.scene().is_some_and(|scene| {
                scene.items.iter().any(|item| {
                    item.animated_weight
                        && !item.text.trim().is_empty()
                        && item
                            .visible()
                            .inset(-item.font_size * 0.5, -item.font_size * 0.5)
                            .intersects(&viewport)
                })
            })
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
        let animation_only = std::mem::take(&mut self.animation_only);
        // The effect clock only advances while animated weights are visible
        // in an active window; it pauses otherwise (like macOS/iOS).
        let animating = self.animation_visible(viewport);
        self.clock.update(animating, Instant::now());
        let seconds = self.clock.seconds();
        let spatial = self.page.scene().is_some_and(|s| s.has_spatial_weight());
        let mut sampling = false;
        if spatial {
            match self.page.spatial_begin(viewport, seconds) {
                Ok(true) => {
                    sampling = true;
                    self.spatial_waits = 0;
                }
                Ok(false) => {
                    // Layout for this viewport is queued: keep the last image
                    // and pump first (bounded, then paint reference weights).
                    self.dirty = true;
                    if self.spatial_waits < 2 {
                        self.spatial_waits += 1;
                        return Ok(());
                    }
                }
                Err(error) => eprintln!("mantle: spatial frame: {error}"),
            }
        }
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
            let page = &self.page;
            let sample = |node: u64, points: &[[f32; 2]]| page.spatial_weights(node, points);
            let sampler: Option<WeightSampler> = if sampling { Some(&sample) } else { None };
            painter.scene(
                scene,
                self.page.images(),
                viewport,
                scale,
                &focus,
                sampler,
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
        let editing = self.address.is_some();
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
        let address = address_spec();
        let shown = self
            .address
            .as_ref()
            .map_or_else(|| self.page.address().to_string(), |e| e.text().to_string());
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
        let stops = with_text(|t| t.caret_stops(&shown, &address));
        let text_width = stops.last().map_or(0.0, |s| s.1);
        let scroll_x = self.address.as_ref().map_or(0.0, |e| e.scroll);
        if let Some(editor) = &self.address
            && editor.has_selection()
        {
            let range = editor.selection();
            let left = LineEditor::x_of(&stops, range.start) - scroll_x;
            let right = LineEditor::x_of(&stops, range.end) - scroll_x;
            commands.push(command(
                Rect::new(text_box.x + left, text_box.y, (right - left).max(1.0), 18.0),
                text_clip,
                [0.35, 0.65, 1.0, 0.35],
            ));
        }
        painter.text(
            &shown,
            &address,
            Rect::new(
                text_box.x - scroll_x,
                text_box.y,
                text_width.max(text_box.width) + 2.0,
                18.0,
            ),
            text_clip,
            [0.1, 0.1, 0.12, 1.0],
            scale,
            true,
            &mut commands,
        )?;
        if let Some(editor) = &self.address {
            let caret = LineEditor::x_of(&stops, editor.caret()) - scroll_x;
            commands.push(command(
                Rect::new(
                    text_box.x + caret.clamp(0.0, text_box.width - 1.0),
                    text_box.y,
                    1.5,
                    18.0,
                ),
                text_clip.inset(-1.0, 0.0),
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
        let result = if animation_only {
            submit_if_changed(self.renderer, &commands, width, height, scale, 0.0, top)
        } else {
            submit(self.renderer, &commands, width, height, scale, 0.0, top)
        };
        painter.end_frame();
        self.animation_at = if animating {
            self.clock.next_tick()
        } else {
            None
        };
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
            WindowEvent::Focused(focused) => {
                self.focused = focused;
                self.request_redraw();
            }
            WindowEvent::Occluded(occluded) => {
                self.occluded = occluded;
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
                if self.pressed && self.address.as_ref().is_some_and(LineEditor::is_dragging) {
                    let index = self.address_index(self.cursor.0);
                    if let Some(editor) = &mut self.address {
                        editor.drag(index);
                    }
                    self.address_scroll_to_caret();
                    self.request_redraw();
                } else if self.cursor.1 < TOOLBAR {
                    self.request_redraw();
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => {
                self.pressed = true;
                self.click();
            }
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Left,
                ..
            } => {
                self.pressed = false;
                if let Some(editor) = &mut self.address {
                    editor.release();
                }
            }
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
        let now = Instant::now();
        let due = self.wake_at.is_some_and(|at| now >= at);
        if self.dirty || due || self.page.runtime_state() == "runnable" || self.page.has_job() {
            self.pump();
        }
        // 240 Hz effect clock: a paint opportunity per state while animated
        // weights are visible. Slow frames skip states; nothing queues.
        if let Some(at) = self.animation_at
            && now >= at
        {
            self.animation_at = None;
            self.animation_only = true;
            self.request_redraw();
        }
        let wake = match (self.wake_at, self.animation_at) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        if self.page.runtime_state() == "runnable" || (self.page.has_job() && !self.fetching) {
            event_loop.set_control_flow(ControlFlow::Poll);
        } else if let Some(at) = wake {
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
        address: None,
        clipboard: Clipboard::detect(force_x11),
        pressed: false,
        focused: true,
        occluded: false,
        clock: AnimationClock::default(),
        animation_at: None,
        animation_only: false,
        spatial_waits: 0,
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

/// The address bar's text style.
fn address_spec() -> TextSpec {
    let mut spec = TextSpec::new(14.0);
    spec.families = vec!["sans-serif".into()];
    spec
}
