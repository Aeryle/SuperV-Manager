//! The Hyper-V console client.
//!
//! Hyper-V serves the screen, keyboard and mouse of every virtual machine on
//! port 2179 of the host, speaking RDP with a twist: the client first names
//! the virtual machine, then goes straight to TLS and signs in before the
//! usual negotiation. This is what Virtual Machine Connection does behind its
//! window; here the same conversation feeds the console inside the
//! application.
//!
//! Sign-in uses the Windows account the application runs as, like Virtual
//! Machine Connection: no password is asked for, stored or sent.
//!
//! For low latency the connection is tuned for a local link: no Nagle delay,
//! no bulk compression, input events written the moment they arrive, and,
//! when Hyper-V offers it to a client on the same computer, the guest's frame
//! buffer read straight from shared memory instead of being encoded, sent
//! and decoded.
//!
//! The same door leads to a second kind of session. Asked for an *enhanced*
//! one, Hyper-V passes the conversation on to the remote desktop service
//! inside the guest instead of answering with the virtual machine's screen
//! and keyboard itself. The guest then signs its user in as it would for
//! any remote desktop client, and brings what the basic session has no way
//! of carrying: a clipboard shared with this computer and a screen that
//! takes the size it is asked for. A guest that is not up yet, or has no
//! such service, does not answer, and the basic session is opened instead.

use super::clipboard;
use super::{Console, Display, Event, Input, InputSink, Key, Locks, MouseButton, Pointer, Request, Transport, Waker};
use eframe::egui::{Color32, ColorImage};
use ironrdp_async::{FramedWrite as _, NetworkClient, single_sequence_step_read};
use ironrdp_cliprdr::CliprdrClient;
use ironrdp_cliprdr::backend::{ClipboardMessage, CliprdrBackendFactory};
use ironrdp_connector::connection_activation::ConnectionActivationState;
use ironrdp_connector::sspi::generator::NetworkRequest;
use ironrdp_connector::{BitmapConfig, ClientConnector, Config, ConnectionResult, ConnectorResult, Credentials, DesktopSize, ServerName};
use ironrdp_core::WriteBuf;
use ironrdp_displaycontrol::client::DisplayControlClient;
use ironrdp_dvc::DrdynvcClient;
use ironrdp_graphics::image_processing::PixelFormat;
use ironrdp_pdu::Action;
use ironrdp_pdu::gcc::{ConnectionType, KeyboardType};
use ironrdp_pdu::geometry::InclusiveRectangle;
use ironrdp_pdu::input::fast_path::{FastPathInputEvent, KeyboardFlags, SynchronizeFlags};
use ironrdp_pdu::input::mouse::PointerFlags;
use ironrdp_pdu::input::mouse_x::PointerXFlags;
use ironrdp_pdu::input::scan_code::KeyboardFlags as ClassicKeyboardFlags;
use ironrdp_pdu::input::sync::SyncToggleFlags;
use ironrdp_pdu::input::{InputEvent, InputEventPdu, MousePdu, MouseXPdu, ScanCodePdu, SyncPdu};
use ironrdp_pdu::mcs::SendDataIndication;
use ironrdp_pdu::rdp::capability_sets::{BitmapCodecs, InputFlags, MajorPlatformType, RailSupportLevel};
use ironrdp_pdu::rdp::client_info::{PerformanceFlags, TimezoneInfo};
use ironrdp_pdu::rdp::headers::{ShareControlHeader, ShareControlPdu, ShareDataPdu};
use ironrdp_pdu::x224::X224;
use ironrdp_session::image::DecodedImage;
use ironrdp_session::{ActiveStage, ActiveStageBuilder, ActiveStageOutput, SessionResult};
use ironrdp_tls::TlsStream;
use ironrdp_tokio::TokioFramed;
use ironrdp_vmconnect::{FrameBufferClient, Mode};
use std::any::Any;
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::sync::mpsc::error::TryRecvError;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(20);
/// A guest that takes an enhanced session answers at once; one that does
/// not should not keep the basic session waiting for long.
const ENHANCED_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// How often an enhanced session looks after what takes time: clipboard
/// transfers that got no answer, a screen size the guest was not ready for.
const UPKEEP_INTERVAL: Duration = Duration::from_secs(2);
/// Pause between the key transitions of typed text, so that a slow guest
/// does not drop any.
const TYPING_INTERVAL: Duration = Duration::from_millis(4);

/// Opens the console of the virtual machine with the given id on this
/// computer. Never blocks: progress and failure arrive as events. To be
/// called on the thread that handles the application's window messages,
/// where this computer's side of a shared clipboard has to live.
pub fn open(vm_id: &str, wake: Waker, request: Request) -> Console {
    let display = Arc::new(Display::default());
    let (input_tx, input_rx) = tokio::sync::mpsc::unbounded_channel();
    let (event_tx, event_rx) = std::sync::mpsc::channel();
    let sink: InputSink = Arc::new(move |input| {
        let _ = input_tx.send(input);
    });

    let mut companion: Option<Box<dyn Any>> = None;
    let enhanced = match request {
        Request::Basic => None,
        Request::Enhanced { size, scale } => {
            let clipboard = match clipboard::share() {
                Ok((shared, channel)) => {
                    companion = Some(Box::new(shared));
                    Some(channel)
                }
                Err(error) => {
                    // The session is worth having without it.
                    let _ = event_tx.send(Event::Notice(t!("The clipboard cannot be shared with the virtual machine: {error}.", error = error)));
                    None
                }
            };
            Some(Enhanced {
                size,
                scale,
                layout: super::platform::keyboard_layout(),
                clipboard,
            })
        }
    };

    let session = Session {
        vm_id: vm_id.to_owned(),
        display: display.clone(),
        events: event_tx.clone(),
        wake: wake.clone(),
    };
    let spawned = std::thread::Builder::new().name("console".into()).spawn(move || {
        let outcome = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(runtime) => runtime.block_on(session.run(input_rx, enhanced)),
            Err(error) => Err(t!("Could not start the console: {error}", error = error)),
        };
        let _ = session.events.send(Event::Closed(outcome));
        (session.wake)();
    });
    if let Err(error) = spawned {
        let _ = event_tx.send(Event::Closed(Err(t!("Could not start the console: {error}", error = error))));
    }
    let console = Console::new(display, sink, event_rx);
    match companion {
        Some(companion) => console.with_companion(companion),
        None => console,
    }
}

struct Session {
    vm_id: String,
    display: Arc<Display>,
    events: Sender<Event>,
    wake: Waker,
}

/// What an enhanced session is opened with.
struct Enhanced {
    /// The guest's screen in pixels, and the scale it draws at in percent.
    size: [u16; 2],
    scale: u16,
    /// The keyboard layout this computer types with, for the guest to use.
    layout: u32,
    clipboard: Option<clipboard::Channel>,
}

/// The kind of session to negotiate.
enum Plan {
    Basic,
    Enhanced {
        size: [u16; 2],
        scale: u16,
        layout: u32,
        clipboard: Option<Box<dyn CliprdrBackendFactory + Send>>,
    },
}

/// A session that has been negotiated.
struct Link {
    framed: TokioFramed<TlsStream<TcpStream>>,
    result: ConnectionResult,
    /// Whether frames come from shared memory; set by the frame callback.
    shared: Arc<AtomicBool>,
    enhanced: bool,
}

/// CredSSP may want to reach a domain controller; the console signs in with
/// the Windows account directly and never does.
struct NoNetwork;

impl NetworkClient for NoNetwork {
    async fn send(&mut self, _request: &NetworkRequest) -> ConnectorResult<Vec<u8>> {
        Err(ironrdp_connector::general_err!("network requests are not used by the console"))
    }
}

/// An error with everything that caused it, on one line.
fn describe(error: &(dyn std::error::Error + 'static)) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(inner) = source {
        let inner_text = inner.to_string();
        if !inner_text.is_empty() && !text.contains(&inner_text) {
            text.push_str(": ");
            text.push_str(&inner_text);
        }
        source = inner.source();
    }
    text
}

fn computer_name() -> String {
    std::env::var("COMPUTERNAME").ok().filter(|name| !name.is_empty()).unwrap_or_else(|| "localhost".to_owned())
}

fn config(client_name: &str, instance_id: Option<String>) -> Config {
    Config {
        // A console has the size of the guest's screen; this is only what
        // the negotiation starts from.
        desktop_size: DesktopSize { width: 1024, height: 768 },
        monitor_layout: None,
        desktop_scale_factor: 0,
        enable_tls: true,
        enable_credssp: true,
        enable_standard_rdp_security: false,
        credentials: Credentials::UsernamePassword {
            username: String::new(),
            password: String::new(),
        },
        domain: None,
        client_build: 0,
        client_name: client_name.to_owned(),
        keyboard_type: KeyboardType::IBM_ENHANCED,
        keyboard_subtype: 0,
        keyboard_functional_keys_count: 12,
        keyboard_layout: 0,
        connection_type: ConnectionType::Lan,
        ime_file_name: String::new(),
        // Plain 32-bit updates: no lossy codec between the guest and the eye.
        bitmap: Some(BitmapConfig {
            lossy_compression: false,
            color_depth: 32,
            codecs: BitmapCodecs(Vec::new()),
        }),
        // Proves to Hyper-V that the client runs on the same computer, which
        // is what unlocks the shared-memory frame buffer.
        dig_product_id: instance_id.unwrap_or_default(),
        client_dir: String::new(),
        alternate_shell: String::new(),
        work_dir: String::new(),
        remote_application_mode: false,
        rail_support_level: RailSupportLevel::empty(),
        platform: MajorPlatformType::WINDOWS,
        hardware_id: None,
        request_data: None,
        autologon: false,
        enable_audio_playback: false,
        enable_audio_capture: false,
        performance_flags: PerformanceFlags::default(),
        license_cache: None,
        timezone_info: TimezoneInfo::default(),
        // Compressing costs time and buys nothing on a local link.
        compression_type: None,
        enable_server_pointer: true,
        pointer_software_rendering: false,
        // One TCP connection carries everything; there is no UDP side
        // channel and no graphics pipeline to negotiate.
        multitransport_flags: None,
        support_dyn_vc_gfx_protocol: false,
    }
}

/// The settings of an enhanced session: the guest's own remote desktop
/// service is asked for a screen of the given size, and for the comforts a
/// local link has no reason to do without.
fn enhanced_config(client_name: &str, size: [u16; 2], scale: u16, layout: u32) -> Config {
    Config {
        desktop_size: DesktopSize { width: size[0], height: size[1] },
        desktop_scale_factor: u32::from(scale),
        keyboard_layout: layout,
        performance_flags: PerformanceFlags::ENABLE_FONT_SMOOTHING | PerformanceFlags::ENABLE_DESKTOP_COMPOSITION,
        // The shared frame buffer is the basic session's.
        ..config(client_name, None)
    }
}

/// What the guest currently holds down, so that it can all be released.
#[derive(Default)]
struct Held {
    keys: Vec<Key>,
    buttons: Vec<MouseButton>,
    pointer: (u16, u16),
}

fn key_event(key: Key, down: bool) -> FastPathInputEvent {
    let mut flags = KeyboardFlags::empty();
    if !down {
        flags |= KeyboardFlags::RELEASE;
    }
    if key.extended {
        flags |= KeyboardFlags::EXTENDED;
    }
    FastPathInputEvent::KeyboardEvent(flags, key.code)
}

fn button_event(button: MouseButton, down: bool, (x, y): (u16, u16)) -> FastPathInputEvent {
    let pressed = |flags: PointerFlags| if down { flags | PointerFlags::DOWN } else { flags };
    let extra = |flags: PointerXFlags| {
        FastPathInputEvent::MouseEventEx(MouseXPdu {
            flags: if down { flags | PointerXFlags::DOWN } else { flags },
            x_position: x,
            y_position: y,
        })
    };
    let main = |flags: PointerFlags| {
        FastPathInputEvent::MouseEvent(MousePdu {
            flags: pressed(flags),
            number_of_wheel_rotation_units: 0,
            x_position: x,
            y_position: y,
        })
    };
    match button {
        MouseButton::Left => main(PointerFlags::LEFT_BUTTON),
        MouseButton::Right => main(PointerFlags::RIGHT_BUTTON),
        MouseButton::Middle => main(PointerFlags::MIDDLE_BUTTON_OR_WHEEL),
        MouseButton::Back => extra(PointerXFlags::BUTTON1),
        MouseButton::Forward => extra(PointerXFlags::BUTTON2),
    }
}

/// Whether the server takes input in the compact form. One that does not
/// say so would silently drop it, and gets the classic messages instead.
fn takes_compact_input(flags: InputFlags) -> bool {
    flags.intersects(InputFlags::FASTPATH_INPUT | InputFlags::FASTPATH_INPUT_2)
}

/// An input event as a classic input message.
fn classic(event: &FastPathInputEvent) -> Option<InputEvent> {
    Some(match event {
        FastPathInputEvent::KeyboardEvent(flags, code) => {
            let mut classic = ClassicKeyboardFlags::empty();
            classic.set(ClassicKeyboardFlags::RELEASE, flags.contains(KeyboardFlags::RELEASE));
            classic.set(ClassicKeyboardFlags::EXTENDED, flags.contains(KeyboardFlags::EXTENDED));
            classic.set(ClassicKeyboardFlags::EXTENDED_1, flags.contains(KeyboardFlags::EXTENDED1));
            InputEvent::ScanCode(ScanCodePdu { flags: classic, key_code: u16::from(*code) })
        }
        FastPathInputEvent::MouseEvent(mouse) => InputEvent::Mouse(mouse.clone()),
        FastPathInputEvent::MouseEventEx(mouse) => InputEvent::MouseX(mouse.clone()),
        FastPathInputEvent::SyncEvent(flags) => InputEvent::Sync(SyncPdu { flags: SyncToggleFlags::from_bits_truncate(u32::from(flags.bits())) }),
        _ => return None,
    })
}

/// The frames that carry `events` to the server.
fn input_frames(stage: &mut ActiveStage, image: &mut DecodedImage, events: &[FastPathInputEvent], compact: bool) -> SessionResult<Vec<ActiveStageOutput>> {
    if compact || events.is_empty() {
        return stage.process_fastpath_input(image, events);
    }
    let mut buffer = WriteBuf::new();
    stage.encode_static(&mut buffer, ShareDataPdu::Input(InputEventPdu(events.iter().filter_map(classic).collect())))?;
    Ok(vec![ActiveStageOutput::ResponseFrame(buffer.filled().to_vec())])
}

fn is_plain_move(event: &FastPathInputEvent) -> bool {
    matches!(event, FastPathInputEvent::MouseEvent(mouse) if mouse.flags == PointerFlags::MOVE)
}

/// What an input asks of the session beyond sending events.
#[derive(Default)]
struct Requests {
    close: bool,
    refresh: bool,
    /// A screen to ask the guest for: width, height, scale in percent.
    resize: Option<(u16, u16, u16)>,
}

/// The next thing this computer's clipboard wants sent; never comes when
/// no clipboard is shared.
async fn next_message(clipboard: &mut Option<UnboundedReceiver<ClipboardMessage>>) -> Option<ClipboardMessage> {
    match clipboard {
        Some(messages) => messages.recv().await,
        None => std::future::pending().await,
    }
}

/// Puts what the clipboard channel has to say on the wire. A clipboard
/// that cannot say something is no reason to end the session.
fn clipboard_frames(stage: &mut ActiveStage, say: impl FnOnce(&mut CliprdrClient) -> ironrdp_pdu::PduResult<ironrdp_cliprdr::CliprdrSvcMessages<ironrdp_cliprdr::Client>>) -> Vec<ActiveStageOutput> {
    let Some(channel) = stage.get_svc_processor_mut::<CliprdrClient>() else { return Vec::new() };
    let Ok(messages) = say(channel) else { return Vec::new() };
    match stage.process_svc_processor_messages(messages) {
        Ok(frame) if !frame.is_empty() => vec![ActiveStageOutput::ResponseFrame(frame)],
        _ => Vec::new(),
    }
}

/// Sends on what this computer's clipboard asks for.
fn clipboard_message(stage: &mut ActiveStage, message: ClipboardMessage) -> Vec<ActiveStageOutput> {
    match message {
        ClipboardMessage::SendInitiateCopy(formats) => clipboard_frames(stage, |channel| channel.initiate_copy(&formats)),
        ClipboardMessage::SendFormatData(data) => clipboard_frames(stage, |channel| channel.submit_format_data(data)),
        ClipboardMessage::SendInitiatePaste(format) => clipboard_frames(stage, |channel| channel.initiate_paste(format)),
        ClipboardMessage::SendInitiateFileCopy(files) => clipboard_frames(stage, |channel| channel.initiate_file_copy(files)),
        ClipboardMessage::SendFileContentsRequest(request) => clipboard_frames(stage, |channel| channel.request_file_contents(request)),
        ClipboardMessage::SendFileContentsResponse(contents) => clipboard_frames(stage, |channel| channel.submit_file_contents(contents)),
        // The clipboard was busy, or held something that cannot be read:
        // the next change is announced again.
        ClipboardMessage::Error(_) => Vec::new(),
    }
}

impl Held {
    fn press(&mut self, key: Key, down: bool) {
        self.keys.retain(|held| *held != key);
        if down {
            self.keys.push(key);
        }
    }

    /// Turns one input into protocol events.
    fn translate(&mut self, input: Input, typing: &mut VecDeque<(Key, bool)>, out: &mut Vec<FastPathInputEvent>, requests: &mut Requests) {
        match input {
            Input::Key { key, down } => {
                self.press(key, down);
                out.push(key_event(key, down));
            }
            Input::Pause => {
                // The one key with a three byte scancode: E1 1D 45.
                let control = |flags| FastPathInputEvent::KeyboardEvent(flags | KeyboardFlags::EXTENDED1, 0x1D);
                let num_lock = |flags| FastPathInputEvent::KeyboardEvent(flags, 0x45);
                out.extend([
                    control(KeyboardFlags::empty()),
                    num_lock(KeyboardFlags::empty()),
                    control(KeyboardFlags::RELEASE),
                    num_lock(KeyboardFlags::RELEASE),
                ]);
            }
            Input::MouseMove { x, y } => {
                self.pointer = (x, y);
                let event = FastPathInputEvent::MouseEvent(MousePdu {
                    flags: PointerFlags::MOVE,
                    number_of_wheel_rotation_units: 0,
                    x_position: x,
                    y_position: y,
                });
                // Only the latest position of a run of moves matters.
                match out.last_mut() {
                    Some(last) if is_plain_move(last) => *last = event,
                    _ => out.push(event),
                }
            }
            Input::MouseButton { button, down, x, y } => {
                self.pointer = (x, y);
                self.buttons.retain(|held| *held != button);
                if down {
                    self.buttons.push(button);
                }
                out.push(button_event(button, down, (x, y)));
            }
            Input::Wheel { units, horizontal, x, y } => {
                self.pointer = (x, y);
                if units != 0 {
                    out.push(FastPathInputEvent::MouseEvent(MousePdu {
                        flags: if horizontal { PointerFlags::HORIZONTAL_WHEEL } else { PointerFlags::VERTICAL_WHEEL },
                        number_of_wheel_rotation_units: units.clamp(-255, 255),
                        x_position: x,
                        y_position: y,
                    }));
                }
            }
            Input::SyncLocks(locks) => {
                let mut flags = SynchronizeFlags::empty();
                flags.set(SynchronizeFlags::NUM_LOCK, locks.num);
                flags.set(SynchronizeFlags::CAPS_LOCK, locks.caps);
                flags.set(SynchronizeFlags::SCROLL_LOCK, locks.scroll);
                out.push(FastPathInputEvent::SyncEvent(flags));
            }
            Input::Type(keys) => typing.extend(keys),
            Input::ReleaseAll => {
                typing.clear();
                for key in std::mem::take(&mut self.keys) {
                    out.push(key_event(key, false));
                }
                for button in std::mem::take(&mut self.buttons) {
                    out.push(button_event(button, false, self.pointer));
                }
            }
            Input::Refresh => requests.refresh = true,
            Input::Resize { width, height, scale } => requests.resize = Some((width, height, scale)),
            Input::Close => requests.close = true,
        }
    }
}

/// The lock keys a Set Keyboard Indicators message reports, if `frame` is one.
fn keyboard_indicators(frame: &[u8], io_channel: u16) -> Option<Locks> {
    let indication = ironrdp_core::decode::<X224<SendDataIndication<'_>>>(frame).ok()?.0;
    if indication.channel_id != io_channel {
        return None;
    }
    let header = ironrdp_core::decode::<ShareControlHeader>(&indication.user_data).ok()?;
    let ShareControlPdu::Data(data) = header.share_control_pdu else { return None };
    let ShareDataPdu::SetKeyboardIndicators(body) = data.share_data_pdu else { return None };
    // unitId (2 bytes), then ledFlags (2 bytes).
    let flags = u16::from_le_bytes([*body.get(2)?, *body.get(3)?]);
    Some(Locks {
        scroll: flags & 0x1 != 0,
        num: flags & 0x2 != 0,
        caps: flags & 0x4 != 0,
    })
}

/// Copies an area of the decoded screen into an image for the UI.
fn copy_area(image: &DecodedImage, rect: &InclusiveRectangle) -> Option<([usize; 2], ColorImage)> {
    let (width, height) = (usize::from(image.width()), usize::from(image.height()));
    if width == 0 || height == 0 {
        return None;
    }
    let left = usize::from(rect.left).min(width - 1);
    let top = usize::from(rect.top).min(height - 1);
    let right = usize::from(rect.right).min(width - 1);
    let bottom = usize::from(rect.bottom).min(height - 1);
    if right < left || bottom < top {
        return None;
    }
    let (area_width, area_height) = (right - left + 1, bottom - top + 1);
    let stride = image.stride();
    let data = image.data();
    let mut pixels = Vec::with_capacity(area_width * area_height);
    for row in top..=bottom {
        let start = row * stride + left * 4;
        let line = data.get(start..start + area_width * 4)?;
        pixels.extend(line.chunks_exact(4).map(|px| Color32::from_rgb(px[0], px[1], px[2])));
    }
    Some(([left, top], ColorImage::new([area_width, area_height], pixels)))
}

fn whole_screen(image: &DecodedImage) -> Option<ColorImage> {
    let rect = InclusiveRectangle {
        left: 0,
        top: 0,
        right: image.width().saturating_sub(1),
        bottom: image.height().saturating_sub(1),
    };
    copy_area(image, &rect).map(|(_, picture)| picture)
}

impl Session {
    fn event(&self, event: Event) {
        let _ = self.events.send(event);
        (self.wake)();
    }

    async fn run(&self, mut inputs: UnboundedReceiver<Input>, enhanced: Option<Enhanced>) -> Result<String, String> {
        if let Some(Enhanced { size, scale, layout, clipboard }) = enhanced {
            let (factory, messages) = match clipboard {
                Some(channel) => (Some(channel.factory), Some(channel.messages)),
                None => (None, None),
            };
            match self.connect(Plan::Enhanced { size, scale, layout, clipboard: factory }).await {
                Ok(link) => return self.serve(link, &mut inputs, messages).await,
                Err(error) => {
                    // Told to stop in the meantime? Whatever else was sent
                    // was meant for a session that never came about.
                    loop {
                        match inputs.try_recv() {
                            Ok(Input::Close) | Err(TryRecvError::Disconnected) => return Ok("Disconnected".to_owned()),
                            Ok(_) => {}
                            Err(TryRecvError::Empty) => break,
                        }
                    }
                    self.event(Event::Refused(error));
                }
            }
        }
        let link = self.connect(Plan::Basic).await?;
        self.serve(link, &mut inputs, None).await
    }

    /// Reaches Hyper-V, names the virtual machine and the kind of session,
    /// signs in and negotiates the session.
    async fn connect(&self, plan: Plan) -> Result<Link, String> {
        let host = computer_name();
        let enhanced = matches!(plan, Plan::Enhanced { .. });

        let stream = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(("localhost", ironrdp_vmconnect::PORT)))
            .await
            .map_err(|_| t!("Hyper-V's console service did not answer (port 2179 on this computer).").to_owned())?
            .map_err(|error| {
                t!("Could not reach Hyper-V's console service (port 2179 on this computer): {error}. Is the Hyper-V Virtual Machine Management service running?", error = error)
            })?;
        // Keystrokes and pointer moves are tiny; waiting to batch them is
        // exactly the latency to avoid.
        let _ = stream.set_nodelay(true);
        let client_address = stream.local_addr().map_err(|error| t!("Could not read the local address: {error}", error = error))?;

        let shared = Arc::new(AtomicBool::new(false));
        let (mode, config, channels, clipboard) = match plan {
            Plan::Basic => {
                let frame_buffer = {
                    let display = self.display.clone();
                    let events = self.events.clone();
                    let wake = self.wake.clone();
                    let shared = shared.clone();
                    FrameBufferClient::new(move |pixels: Vec<u32>, width: u16, height: u16| {
                        let size = [usize::from(width), usize::from(height)];
                        if pixels.len() != size[0] * size[1] || pixels.is_empty() {
                            return;
                        }
                        let pixels = pixels.iter().map(|px| Color32::from_rgb((px >> 16) as u8, (px >> 8) as u8, *px as u8)).collect();
                        display.push_full(ColorImage::new(size, pixels));
                        if !shared.swap(true, Ordering::Relaxed) {
                            let _ = events.send(Event::Connected(Transport::SharedMemory));
                        }
                        wake();
                    })
                };
                let instance_id = ironrdp_vmconnect::local_instance_id().ok();
                (Mode::Basic, config(&host, instance_id), DrdynvcClient::new().with_dynamic_channel(frame_buffer), None)
            }
            Plan::Enhanced { size, scale, layout, clipboard } => {
                // The channel a new screen size is asked for through.
                let display_control = DisplayControlClient::new(|_| Ok(Vec::new()));
                (Mode::Enhanced, enhanced_config(&host, size, scale, layout), DrdynvcClient::new().with_dynamic_channel(display_control), clipboard)
            }
        };

        let handshake = async {
            let mut framed = TokioFramed::new(stream);
            let named = ironrdp_vmconnect::send_preconnection_blob(&mut framed, &self.vm_id, mode)
                .await
                .map_err(|error| t!("Could not select the virtual machine: {error}", error = describe(&error)))?;
            let stream = framed.into_inner_no_leftover();

            let (stream, certificate) = ironrdp_tls::upgrade(stream, &host)
                .await
                .map_err(|error| t!("Could not secure the connection to Hyper-V: {error}. The virtual machine may not be running.", error = error))?;
            let public_key = ironrdp_tls::extract_tls_server_public_key(&certificate)
                .ok_or_else(|| t!("Hyper-V presented a certificate without a public key.").to_owned())?
                .to_vec();
            let mut framed = TokioFramed::new(stream);

            let mut connector = ClientConnector::new(config, client_address).with_static_channel(channels);
            if let Some(factory) = clipboard {
                connector.attach_static_channel(CliprdrClient::new(factory.build_cliprdr_backend()));
            }

            let upgraded = ironrdp_vmconnect::connect_front_with_current_user(named, &mut framed, &mut connector, ServerName::new(host.clone()), &public_key)
                .await
                .map_err(|error| {
                    t!("Hyper-V did not accept this Windows account for the console. Run Super-V Manager as administrator, or add the account to the Hyper-V Administrators group. ({error})", error = describe(&error))
                })?;
            let outcome = ironrdp_async::connect_finalize(upgraded, connector, &mut framed, &mut NoNetwork, ServerName::new(host.clone()), public_key, None)
                .await
                .map_err(|error| t!("The console session could not be set up: {error}", error = describe(&error)))?;
            let result = outcome
                .into_connected()
                .map_err(|error| t!("The console session could not be set up: {error}", error = describe(&error)))?;
            Ok::<_, String>((framed, result))
        };
        let (limit, silence) = if enhanced {
            (ENHANCED_HANDSHAKE_TIMEOUT, t!("The virtual machine did not answer the request for an enhanced session."))
        } else {
            (HANDSHAKE_TIMEOUT, t!("Hyper-V stopped answering while the console was being set up."))
        };
        let (framed, result) = tokio::time::timeout(limit, handshake).await.map_err(|_| silence.to_owned())??;
        Ok(Link { framed, result, shared, enhanced })
    }

    /// Carries a negotiated session until it ends.
    async fn serve(&self, link: Link, inputs: &mut UnboundedReceiver<Input>, mut clipboard: Option<UnboundedReceiver<ClipboardMessage>>) -> Result<String, String> {
        let Link { mut framed, result, shared, enhanced } = link;
        let mut io_channel = result.io_channel_id;
        let mut compact_input = takes_compact_input(result.input_flags);
        let activation = result.activation_factory;
        let mut image = DecodedImage::new(PixelFormat::RgbA32, result.desktop_size.width, result.desktop_size.height);
        let mut stage = ActiveStageBuilder {
            static_channels: result.static_channels,
            user_channel_id: result.user_channel_id,
            io_channel_id: result.io_channel_id,
            message_channel_id: result.message_channel_id,
            share_id: result.share_id,
            compression_type: result.compression_type,
            enable_server_pointer: result.enable_server_pointer,
            pointer_software_rendering: result.pointer_software_rendering,
        }
        .build();

        if !shared.load(Ordering::Relaxed) {
            if let Some(screen) = whole_screen(&image) {
                self.display.push_full(screen);
            }
            self.event(Event::Connected(if enhanced { Transport::Enhanced } else { Transport::Stream }));
        }

        let mut held = Held::default();
        let mut typing: VecDeque<(Key, bool)> = VecDeque::new();
        let mut events_out: Vec<FastPathInputEvent> = Vec::new();
        let mut upkeep = tokio::time::interval(UPKEEP_INTERVAL);
        upkeep.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // A screen size the guest has yet to be asked for.
        let mut wanted_screen: Option<(u16, u16, u16)> = None;

        loop {
            let mut requests = Requests::default();
            let mut look_after = false;
            let mut outputs = tokio::select! {
                frame = framed.read_pdu() => {
                    let (action, payload) = frame.map_err(|error| t!("The connection to the console was lost: {error}", error = error))?;
                    if action == Action::X224
                        && let Some(locks) = keyboard_indicators(&payload, io_channel)
                    {
                        self.event(Event::Leds(locks));
                    }
                    stage
                        .process(&mut image, action, &payload, None)
                        .map_err(|error| t!("The console sent something unexpected: {error}", error = describe(&error)))?
                }
                input = inputs.recv() => {
                    // Every sender is gone: the console was dropped.
                    let Some(first) = input else { return Ok("Disconnected".to_owned()) };
                    events_out.clear();
                    held.translate(first, &mut typing, &mut events_out, &mut requests);
                    while let Ok(more) = inputs.try_recv() {
                        held.translate(more, &mut typing, &mut events_out, &mut requests);
                    }
                    input_frames(&mut stage, &mut image, &events_out, compact_input).map_err(|error| t!("Input could not be sent: {error}", error = describe(&error)))?
                }
                () = tokio::time::sleep(TYPING_INTERVAL), if !typing.is_empty() => {
                    events_out.clear();
                    if let Some((key, down)) = typing.pop_front() {
                        held.press(key, down);
                        events_out.push(key_event(key, down));
                    }
                    input_frames(&mut stage, &mut image, &events_out, compact_input).map_err(|error| t!("Input could not be sent: {error}", error = describe(&error)))?
                }
                message = next_message(&mut clipboard) => match message {
                    Some(message) => clipboard_message(&mut stage, message),
                    None => {
                        // This computer's side is gone.
                        clipboard = None;
                        Vec::new()
                    }
                },
                _ = upkeep.tick(), if enhanced => {
                    look_after = true;
                    clipboard_frames(&mut stage, |channel| channel.drive_timeouts())
                }
            };

            if let Some(screen) = requests.resize.take() {
                wanted_screen = Some(screen);
                look_after = true;
            }
            if enhanced
                && look_after
                && let Some((width, height, scale)) = wanted_screen
            {
                match stage.encode_resize(u32::from(width), u32::from(height), Some(u32::from(scale)), None) {
                    Some(Ok(frame)) => {
                        outputs.push(ActiveStageOutput::ResponseFrame(frame));
                        wanted_screen = None;
                    }
                    // Not something this guest can be asked.
                    Some(Err(_)) => wanted_screen = None,
                    // The guest has not opened that channel yet: later.
                    None => {}
                }
            }

            let mut dirty = false;
            for output in outputs {
                match output {
                    ActiveStageOutput::ResponseFrame(frame) => {
                        framed
                            .write_all(&frame)
                            .await
                            .map_err(|error| t!("The connection to the console was lost: {error}", error = error))?;
                    }
                    ActiveStageOutput::GraphicsUpdate(area) => {
                        if !shared.load(Ordering::Relaxed)
                            && let Some((pos, picture)) = copy_area(&image, &area)
                        {
                            self.display.push_part(pos, picture);
                            dirty = true;
                        }
                    }
                    ActiveStageOutput::PointerDefault => self.event(Event::Pointer(Pointer::Default)),
                    ActiveStageOutput::PointerHidden => self.event(Event::Pointer(Pointer::Hidden)),
                    ActiveStageOutput::PointerBitmap(pointer) => {
                        let size = [usize::from(pointer.width), usize::from(pointer.height)];
                        self.event(Event::Pointer(Pointer::from_rgba(size, &pointer.bitmap_data, [pointer.hotspot_x, pointer.hotspot_y])));
                    }
                    ActiveStageOutput::Terminate(reason) => return Ok(reason.description()),
                    ActiveStageOutput::DeactivateAll => {
                        // The guest changed its screen resolution: the session
                        // is negotiated again for the new size.
                        let mut sequence = activation.create();
                        let mut buffer = WriteBuf::new();
                        loop {
                            let written = single_sequence_step_read(&mut framed, &mut sequence, &mut buffer)
                                .await
                                .map_err(|error| t!("The console could not follow the new screen size: {error}", error = describe(&error)))?;
                            if written.size().is_some() {
                                framed
                                    .write_all(buffer.filled())
                                    .await
                                    .map_err(|error| t!("The connection to the console was lost: {error}", error = error))?;
                            }
                            if let ConnectionActivationState::Finalized {
                                desktop_size,
                                share_id,
                                input_flags,
                                enable_server_pointer,
                                pointer_software_rendering,
                                static_channel_chunk_size,
                                ..
                            } = sequence.connection_activation_state()
                            {
                                io_channel = sequence.io_channel_id();
                                compact_input = takes_compact_input(input_flags);
                                image = DecodedImage::new(PixelFormat::RgbA32, desktop_size.width, desktop_size.height);
                                stage.reactivate(
                                    sequence.io_channel_id(),
                                    sequence.user_channel_id(),
                                    share_id,
                                    enable_server_pointer,
                                    pointer_software_rendering,
                                    static_channel_chunk_size,
                                );
                                if !shared.load(Ordering::Relaxed)
                                    && let Some(screen) = whole_screen(&image)
                                {
                                    self.display.push_full(screen);
                                    dirty = true;
                                }
                                break;
                            }
                        }
                    }
                    _ => {}
                }
            }

            if requests.refresh
                && !shared.load(Ordering::Relaxed)
                && let Some(screen) = whole_screen(&image)
            {
                self.display.push_full(screen);
                dirty = true;
            }
            if dirty {
                (self.wake)();
            }
            if requests.close {
                return Ok("Disconnected".to_owned());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn translate(inputs: Vec<Input>) -> (Held, Vec<FastPathInputEvent>, VecDeque<(Key, bool)>, Requests) {
        let mut held = Held::default();
        let mut typing = VecDeque::new();
        let mut out = Vec::new();
        let mut requests = Requests::default();
        for input in inputs {
            held.translate(input, &mut typing, &mut out, &mut requests);
        }
        (held, out, typing, requests)
    }

    fn stage(channels: ironrdp_svc::StaticChannelSet) -> ActiveStage {
        ActiveStageBuilder {
            static_channels: channels,
            user_channel_id: 1002,
            io_channel_id: 1003,
            message_channel_id: None,
            share_id: 1,
            compression_type: None,
            enable_server_pointer: true,
            pointer_software_rendering: false,
        }
        .build()
    }

    #[test]
    fn the_enhanced_session_asks_for_the_screen_it_is_given() {
        let basic = config("HOST", Some("instance".into()));
        let enhanced = enhanced_config("HOST", [1364, 768], 150, 0x40C);
        assert_eq!((enhanced.desktop_size.width, enhanced.desktop_size.height), (1364, 768));
        assert_eq!(enhanced.desktop_scale_factor, 150);
        assert_eq!(enhanced.keyboard_layout, 0x40C);
        assert!(enhanced.performance_flags.contains(PerformanceFlags::ENABLE_FONT_SMOOTHING));
        // Proof of being on the same computer is for the basic session's
        // shared frame buffer only.
        assert_eq!(basic.dig_product_id, "instance");
        assert!(enhanced.dig_product_id.is_empty());
        // Either way Hyper-V is signed in to with the Windows account, and
        // nothing is sent on to the guest: it asks its user itself.
        for config in [&basic, &enhanced] {
            assert!(config.enable_tls && config.enable_credssp && !config.autologon);
            assert!(matches!(&config.credentials, Credentials::UsernamePassword { username, password } if username.is_empty() && password.is_empty()));
            assert_eq!(config.client_name, "HOST");
        }
    }

    #[test]
    fn a_new_screen_size_is_asked_for_not_typed() {
        let (held, out, typing, requests) = translate(vec![Input::Resize { width: 800, height: 600, scale: 100 }, Input::Resize { width: 1280, height: 720, scale: 125 }]);
        assert!(out.is_empty() && typing.is_empty() && held.keys.is_empty());
        // Only the latest one matters.
        assert_eq!(requests.resize, Some((1280, 720, 125)));
        assert!(!requests.close && !requests.refresh);
    }

    #[test]
    fn the_clipboard_speaks_through_its_channel_and_never_ends_the_session() {
        use ironrdp_cliprdr::pdu::ClipboardFormatId;
        use ironrdp_cliprdr_native::StubClipboard;
        use std::any::TypeId;

        let mut channels = ironrdp_svc::StaticChannelSet::new();
        channels.insert(CliprdrClient::new(StubClipboard::new().backend_factory().build_cliprdr_backend()));
        channels.attach_channel_id(TypeId::of::<CliprdrClient>(), 1005);
        let mut with_clipboard = stage(channels);

        // What is on this computer's clipboard is announced to the guest.
        let announced = clipboard_message(&mut with_clipboard, ClipboardMessage::SendInitiateCopy(Vec::new()));
        assert!(matches!(announced.as_slice(), [ActiveStageOutput::ResponseFrame(frame)] if !frame.is_empty()));
        // Asking the guest for data before it has said what it holds is
        // refused by the channel: nothing is sent, and nothing breaks.
        assert!(clipboard_message(&mut with_clipboard, ClipboardMessage::SendInitiatePaste(ClipboardFormatId::CF_UNICODETEXT)).is_empty());
        // Nothing is waiting for an answer, so looking after it sends nothing.
        assert!(clipboard_frames(&mut with_clipboard, |channel| channel.drive_timeouts()).is_empty());
        let failure: Box<dyn std::error::Error + Send + Sync> = "the clipboard is busy".into();
        assert!(clipboard_message(&mut with_clipboard, ClipboardMessage::Error(Box::new(std::io::Error::other(failure)))).is_empty());

        // A session without the channel (the basic one, or a guest that
        // does not share its clipboard) has nothing to say.
        let mut without = stage(ironrdp_svc::StaticChannelSet::new());
        assert!(clipboard_message(&mut without, ClipboardMessage::SendInitiateCopy(Vec::new())).is_empty());
        // And a screen size cannot be asked for where there is no channel for it.
        assert!(without.encode_resize(1280, 720, Some(100), None).is_none());
    }

    #[test]
    fn nothing_comes_from_a_clipboard_that_is_not_shared() {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        runtime.block_on(async {
            let mut none = None;
            assert!(tokio::time::timeout(Duration::from_millis(20), next_message(&mut none)).await.is_err(), "waits for ever");
            let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
            let mut shared = Some(receiver);
            sender.send(ClipboardMessage::SendInitiateCopy(Vec::new())).unwrap();
            assert!(matches!(next_message(&mut shared).await, Some(ClipboardMessage::SendInitiateCopy(_))));
            // This computer's side going away is told apart from silence.
            drop(sender);
            assert!(next_message(&mut shared).await.is_none());
        });
    }

    #[test]
    fn keys_carry_their_flags() {
        let (held, out, ..) = translate(vec![
            Input::Key { key: Key::new(0x47), down: true },
            Input::Key { key: Key::ext(0x47), down: true },
            Input::Key { key: Key::new(0x47), down: false },
        ]);
        assert_eq!(
            out,
            vec![
                FastPathInputEvent::KeyboardEvent(KeyboardFlags::empty(), 0x47),
                FastPathInputEvent::KeyboardEvent(KeyboardFlags::EXTENDED, 0x47),
                FastPathInputEvent::KeyboardEvent(KeyboardFlags::RELEASE, 0x47),
            ]
        );
        assert_eq!(held.keys, vec![Key::ext(0x47)]);
    }

    #[test]
    fn runs_of_pointer_moves_collapse() {
        let (held, out, ..) = translate(vec![
            Input::MouseMove { x: 1, y: 1 },
            Input::MouseMove { x: 2, y: 2 },
            Input::MouseButton { button: MouseButton::Left, down: true, x: 2, y: 2 },
            Input::MouseMove { x: 3, y: 3 },
            Input::MouseMove { x: 4, y: 4 },
        ]);
        assert_eq!(out.len(), 3);
        assert!(matches!(&out[0], FastPathInputEvent::MouseEvent(m) if m.x_position == 2 && m.flags == PointerFlags::MOVE));
        assert!(matches!(&out[1], FastPathInputEvent::MouseEvent(m) if m.flags == PointerFlags::LEFT_BUTTON | PointerFlags::DOWN));
        assert!(matches!(&out[2], FastPathInputEvent::MouseEvent(m) if m.x_position == 4));
        assert_eq!(held.pointer, (4, 4));
    }

    #[test]
    fn release_all_lets_go_of_keys_and_buttons() {
        let (held, out, typing, _) = translate(vec![
            Input::Key { key: Key::LEFT_CTRL, down: true },
            Input::MouseButton { button: MouseButton::Right, down: true, x: 9, y: 8 },
            Input::Type(vec![(Key::new(0x1E), true)]),
            Input::ReleaseAll,
        ]);
        assert!(held.keys.is_empty() && held.buttons.is_empty() && typing.is_empty());
        assert_eq!(out[2], FastPathInputEvent::KeyboardEvent(KeyboardFlags::RELEASE, 0x1D));
        assert!(matches!(&out[3], FastPathInputEvent::MouseEvent(m) if m.flags == PointerFlags::RIGHT_BUTTON && (m.x_position, m.y_position) == (9, 8)));
    }

    #[test]
    fn lock_state_wheel_and_requests() {
        let (_, out, typing, requests) = translate(vec![
            Input::SyncLocks(Locks { num: true, caps: false, scroll: true }),
            Input::Wheel { units: -120, horizontal: false, x: 0, y: 0 },
            Input::Wheel { units: 0, horizontal: true, x: 0, y: 0 },
            Input::Pause,
            Input::Type(vec![(Key::ENTER, true), (Key::ENTER, false)]),
            Input::Refresh,
            Input::Close,
        ]);
        assert_eq!(out[0], FastPathInputEvent::SyncEvent(SynchronizeFlags::NUM_LOCK | SynchronizeFlags::SCROLL_LOCK));
        assert!(matches!(&out[1], FastPathInputEvent::MouseEvent(m) if m.flags == PointerFlags::VERTICAL_WHEEL && m.number_of_wheel_rotation_units == -120));
        // The empty wheel event is dropped; Pause is four events.
        assert_eq!(out.len(), 6);
        assert_eq!(out[2], FastPathInputEvent::KeyboardEvent(KeyboardFlags::EXTENDED1, 0x1D));
        assert_eq!(typing.len(), 2);
        assert!(requests.refresh && requests.close);
    }

    #[test]
    fn input_has_a_classic_form_for_servers_that_want_it() {
        assert!(takes_compact_input(InputFlags::SCANCODES | InputFlags::FASTPATH_INPUT_2));
        assert!(takes_compact_input(InputFlags::FASTPATH_INPUT));
        assert!(!takes_compact_input(InputFlags::SCANCODES | InputFlags::MOUSEX));

        let key = |flags, code| classic(&FastPathInputEvent::KeyboardEvent(flags, code));
        assert_eq!(key(KeyboardFlags::empty(), 0x1E), Some(InputEvent::ScanCode(ScanCodePdu { flags: ClassicKeyboardFlags::empty(), key_code: 0x1E })));
        assert_eq!(
            key(KeyboardFlags::RELEASE | KeyboardFlags::EXTENDED, 0x4B),
            Some(InputEvent::ScanCode(ScanCodePdu { flags: ClassicKeyboardFlags::RELEASE | ClassicKeyboardFlags::EXTENDED, key_code: 0x4B }))
        );
        assert_eq!(
            key(KeyboardFlags::EXTENDED1, 0x1D),
            Some(InputEvent::ScanCode(ScanCodePdu { flags: ClassicKeyboardFlags::EXTENDED_1, key_code: 0x1D }))
        );
        let moved = MousePdu { flags: PointerFlags::MOVE, number_of_wheel_rotation_units: 0, x_position: 7, y_position: 9 };
        assert_eq!(classic(&FastPathInputEvent::MouseEvent(moved.clone())), Some(InputEvent::Mouse(moved)));
        assert_eq!(
            classic(&FastPathInputEvent::SyncEvent(SynchronizeFlags::NUM_LOCK | SynchronizeFlags::CAPS_LOCK)),
            Some(InputEvent::Sync(SyncPdu { flags: SyncToggleFlags::NUM_LOCK | SyncToggleFlags::CAPS_LOCK }))
        );
        assert_eq!(classic(&FastPathInputEvent::QoeEvent(1)), None);

        // The whole message: a count, padding, then for each event a time,
        // its kind (4 = scancode) and the event itself.
        let events = [key(KeyboardFlags::empty(), 0x1E).unwrap(), key(KeyboardFlags::RELEASE, 0x1E).unwrap()];
        let bytes = ironrdp_core::encode_vec(&InputEventPdu(events.to_vec())).unwrap();
        assert_eq!(
            bytes,
            [2, 0, 0, 0, 0, 0, 0, 0, 4, 0, 0, 0, 0x1E, 0, 0, 0, 0, 0, 0, 0, 4, 0, 0, 0x80, 0x1E, 0, 0, 0]
        );
    }

    #[test]
    fn screen_areas_are_copied_and_clamped() {
        let mut image = DecodedImage::new(PixelFormat::RgbA32, 4, 3);
        let _ = &mut image;
        let (pos, picture) = copy_area(&image, &InclusiveRectangle { left: 1, top: 1, right: 9, bottom: 9 }).unwrap();
        assert_eq!(pos, [1, 1]);
        assert_eq!(picture.resolution(), [3, 2]);
        assert_eq!(whole_screen(&image).unwrap().resolution(), [4, 3]);
        assert!(copy_area(&image, &InclusiveRectangle { left: 3, top: 0, right: 1, bottom: 0 }).is_none());
        assert!(whole_screen(&DecodedImage::new(PixelFormat::RgbA32, 0, 0)).is_none());
    }

    #[test]
    fn other_frames_are_not_keyboard_indicators() {
        assert_eq!(keyboard_indicators(&[], 1003), None);
        assert_eq!(keyboard_indicators(&[0x03, 0x00, 0x00, 0x07, 0x02, 0xF0, 0x80], 1003), None);
    }
}
