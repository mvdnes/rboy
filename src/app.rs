use std::sync::mpsc::Sender;

use crate::tint::TintColor;
use crate::tint::Tinter;
use crate::GBEvent;
use crate::RenderOptions;
use glium::glutin::surface::WindowSurface;
use glium::{backend::glutin::Display, Texture2d};
use winit::event::WindowEvent;
use winit::keyboard::Key;
use winit::keyboard::NamedKey;
use winit::{application::ApplicationHandler, window::Window};

#[cfg(target_os = "windows")]
use winit::platform::windows::WindowAttributesExtWindows;

/// A do-nothing substitute to get around the lack of `with_drag_and_drop` in
/// non-windows builds of winit.
#[cfg(not(target_os = "windows"))]
trait DummyWindowExt: Sized {
    fn with_drag_and_drop(self, _: bool) -> Self {
        self
    }
}
#[cfg(not(target_os = "windows"))]
impl DummyWindowExt for winit::window::WindowAttributes {}

pub type EventSender = Sender<GBEvent>;
const PAUSE_TINT: TintColor = TintColor::new(0.0, 0.2, 0.0, 0.6);

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum BackgroundMode {
    Play,
    Pause,
}

pub struct App {
    name: String,
    head: Option<AppHead>,
    scale: u32,
    background: BackgroundMode,
    paused: bool,
    muted: bool,
    render_options: RenderOptions,
    event_sender: EventSender,
}

struct AppHead {
    window: Window,
    display: Display<WindowSurface>,
    texture: Texture2d,
    tinter: Tinter,
}

impl App {
    pub fn new(
        name: String,
        scale: u32,
        background: BackgroundMode,
        event_sender: EventSender,
    ) -> App {
        App {
            name,
            scale,
            background,
            paused: false,
            muted: false,
            render_options: RenderOptions::default(),
            head: None,
            event_sender,
        }
    }
    fn initial_title(&self) -> String {
        format!("RBoy - {}", self.name)
    }
    fn update_title(&self) {
        let Some(head) = &self.head else {
            return;
        };
        let mut title = self.initial_title();
        if self.paused {
            title.push_str(" - Pause");
        }
        if self.muted {
            title.push_str(" - Mute");
        }
        head.window.set_title(&title);
    }
}

impl ApplicationHandler<Vec<u8>> for App {
    fn resumed(&mut self, event_loop: &winit::event_loop::ActiveEventLoop) {
        let attributes = Window::default_attributes()
            .with_title(self.initial_title())
            // with_drag_and_drop = false is necessary to avoid potential audio issues on some Windows machines.
            .with_drag_and_drop(false);
        let (window, display) = glium::backend::glutin::SimpleWindowBuilder::new()
            .set_window_builder(attributes)
            .build(event_loop);
        set_window_size(&window, self.scale);
        let texture = glium::texture::texture2d::Texture2d::empty_with_format(
            &display,
            glium::texture::UncompressedFloatFormat::U8U8U8,
            glium::texture::MipmapsOption::NoMipmap,
            rboy::SCREEN_W as u32,
            rboy::SCREEN_H as u32,
        )
        .unwrap();
        let tinter = Tinter::new(&display);
        self.head = Some(AppHead {
            window,
            display,
            texture,
            tinter,
        });
    }

    fn user_event(&mut self, _event_loop: &winit::event_loop::ActiveEventLoop, event: Vec<u8>) {
        let Some(head) = &mut self.head else {
            return;
        };
        write_to_texture(&mut head.texture, &event);
        head.window.request_redraw();
    }

    fn window_event(
        &mut self,
        event_loop: &winit::event_loop::ActiveEventLoop,
        window_id: winit::window::WindowId,
        event: winit::event::WindowEvent,
    ) {
        let Some(head) = &mut self.head else {
            return;
        };
        if head.window.id() != window_id {
            return;
        }
        let event_sender = &mut self.event_sender;
        let send = |event: GBEvent| {
            _ = event_sender.send(event);
        };
        let back_pause = self.background == BackgroundMode::Pause;
        use winit::event::ElementState as S;
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::RedrawRequested => {
                use glium::Surface;
                let interpolation_type = if self.render_options.linear_interpolation {
                    glium::uniforms::MagnifySamplerFilter::Linear
                } else {
                    glium::uniforms::MagnifySamplerFilter::Nearest
                };
                // We use a custom BlitTarget to transform OpenGL coordinates to row-column coordinates
                let mut target = head.display.draw();
                let (target_w, target_h) = target.get_dimensions();
                head.texture.as_surface().blit_whole_color_to(
                    &target,
                    &glium::BlitTarget {
                        left: 0,
                        bottom: target_h,
                        width: target_w as i32,
                        height: -(target_h as i32),
                    },
                    interpolation_type,
                );
                if self.paused {
                    _ = head.tinter.tint(&mut target, PAUSE_TINT);
                }
                head.window.pre_present_notify();
                target.finish().unwrap();
            }
            WindowEvent::Focused(true) if !self.paused && back_pause => send(GBEvent::Wake),
            WindowEvent::Focused(false) if !self.paused && back_pause => send(GBEvent::Sleep),
            WindowEvent::KeyboardInput {
                event: keyevent, ..
            } => match (keyevent.state, keyevent.logical_key.as_ref()) {
                (S::Pressed, Key::Named(NamedKey::Escape) | Key::Character("p" | "P")) => {
                    self.paused = !self.paused;
                    if self.paused {
                        send(GBEvent::Sleep);
                        head.window.request_redraw();
                    } else {
                        send(GBEvent::Wake);
                    }
                    self.update_title();
                }
                (S::Pressed, Key::Character("q" | "Q")) if self.paused => event_loop.exit(),
                (S::Pressed, Key::Character("1")) => set_window_size(&head.window, 1),
                (S::Pressed, Key::Character("2")) => set_window_size(&head.window, 2),
                (S::Pressed, Key::Character("3")) => set_window_size(&head.window, 3),
                (S::Pressed, Key::Character("4")) => set_window_size(&head.window, 4),
                (S::Pressed, Key::Character("5")) => set_window_size(&head.window, 5),
                (S::Pressed, Key::Character("6")) => set_window_size(&head.window, 6),
                (S::Pressed, Key::Character("r" | "R")) => {
                    set_window_size(&head.window, self.scale)
                }
                (S::Pressed, Key::Character("m" | "M")) => {
                    self.muted = !self.muted;
                    if self.muted {
                        send(GBEvent::Mute);
                    } else {
                        send(GBEvent::Unmute);
                    }
                    self.update_title();
                }
                (S::Pressed, Key::Named(NamedKey::Shift)) => send(GBEvent::SpeedUp),
                (S::Released, Key::Named(NamedKey::Shift)) => send(GBEvent::SpeedDown),
                (S::Pressed, Key::Character("t" | "T")) => {
                    self.render_options.linear_interpolation =
                        !self.render_options.linear_interpolation;
                }
                (S::Pressed, winitkey) => {
                    if let Some(key) = winit_to_keypad(winitkey) {
                        send(GBEvent::KeyDown(key));
                    }
                }
                (S::Released, winitkey) => {
                    if let Some(key) = winit_to_keypad(winitkey) {
                        send(GBEvent::KeyUp(key));
                    }
                }
            },
            _ => (),
        }
    }
}

fn set_window_size(window: &winit::window::Window, scale: u32) {
    let _ = window.request_inner_size(winit::dpi::LogicalSize::<u32>::from((
        rboy::SCREEN_W as u32 * scale,
        rboy::SCREEN_H as u32 * scale,
    )));
}

fn winit_to_keypad(key: winit::keyboard::Key<&str>) -> Option<rboy::KeypadKey> {
    use winit::keyboard::{Key, NamedKey};
    match key {
        Key::Character("Z" | "z") => Some(rboy::KeypadKey::A),
        Key::Character("X" | "x") => Some(rboy::KeypadKey::B),
        Key::Named(NamedKey::ArrowUp) => Some(rboy::KeypadKey::Up),
        Key::Named(NamedKey::ArrowDown) => Some(rboy::KeypadKey::Down),
        Key::Named(NamedKey::ArrowLeft) => Some(rboy::KeypadKey::Left),
        Key::Named(NamedKey::ArrowRight) => Some(rboy::KeypadKey::Right),
        Key::Named(NamedKey::Space) => Some(rboy::KeypadKey::Select),
        Key::Named(NamedKey::Enter) => Some(rboy::KeypadKey::Start),
        _ => None,
    }
}

fn write_to_texture(texture: &mut glium::texture::texture2d::Texture2d, datavec: &[u8]) {
    let rawimage2d = glium::texture::RawImage2d {
        data: std::borrow::Cow::Borrowed(datavec),
        width: rboy::SCREEN_W as u32,
        height: rboy::SCREEN_H as u32,
        format: glium::texture::ClientFormat::U8U8U8,
    };
    texture.write(
        glium::Rect {
            left: 0,
            bottom: 0,
            width: rboy::SCREEN_W as u32,
            height: rboy::SCREEN_H as u32,
        },
        rawimage2d,
    );
}
