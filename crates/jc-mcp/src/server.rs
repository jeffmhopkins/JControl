//! The MCP server `jcontrol mcp` runs on stdio: its tools, their arguments, and how each
//! becomes one [`Call`] to the JControl process and its [`Reply`] becomes a tool result.
//!
//! Every tool names its target PC, and every pointer tool its monitor, with coordinates in
//! that monitor's pixels, the same pixels `screenshot` returns. A refused call is a tool
//! error that says which switch refused it, so the agent can tell the user (ADR-0017).

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use jc_proto::msg::{
    AgentAction, AgentText, AgentWindow, Button, Monitor, MonitorPoint, WHEEL_NOTCH, Wheel,
};
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::tool::ToolCallContext;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{
    CacheScope, CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock,
    Implementation, ListToolsResult, PaginatedRequestParams, ProtocolVersion, ResultType,
    ServerCapabilities, ServerConfig,
};
use rmcp::service::{NotificationContext, RequestContext, RoleServer};
use rmcp::{ErrorData, ServerHandler, schemars, tool, tool_handler, tool_router};
use serde::{Deserialize, Serialize};

use crate::crop::{Region, crop};
use crate::keys::parse_chord;
use crate::relay::{Call, Reply};

/// A boxed future, so [`Relay`] can be used as a trait object.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Where the server sends its calls: the JControl process, over the local channel
/// ([`crate::run::ChannelRelay`]), or a fake in tests.
pub trait Relay: Send + Sync + 'static {
    /// The MCP client finished starting and gave its name, which the relay may use as the
    /// agent's name and to ask to pair.
    fn started(self: Arc<Self>, client_name: &str);

    /// Sends one call and waits for its reply. `Err` is a message for the agent saying
    /// why the call couldn't be made at all, such as JControl not running.
    fn call(&self, call: Call) -> BoxFuture<'_, Result<Reply, String>>;
}

/// What the server tells the MCP client about itself.
const INSTRUCTIONS: &str = "JControl lets you see and use the user's PCs: this one and the PCs \
it is paired with. Call list_pcs first, then list_monitors for a PC. Coordinates are pixels \
from the monitor's top-left corner, the same pixels screenshot returns. To look at one \
window, find it with list_windows and call screenshot_window with its id, which shows \
it even when other windows cover it; focus_window brings it to the front before you \
click or type there. The user sees a banner while you act, and any movement of their own mouse or keyboard stops you. To paste, \
set_clipboard then key_press ctrl+v; send_file hands a PC a file from this one. A refused \
call names the switch that refused it, which only the user can turn on, on that PC.";

/// The MCP server.
#[derive(Clone)]
pub struct McpServer {
    relay: Arc<dyn Relay>,
    tool_router: ToolRouter<Self>,
    /// The relay was told the client started: once, on whichever comes first.
    started: Arc<AtomicBool>,
}

impl std::fmt::Debug for McpServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpServer").finish_non_exhaustive()
    }
}

/// A tool's target PC.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct PcArgs {
    /// The PC: its name or its id from list_pcs.
    pub pc: String,
}

/// A screenshot: one monitor, or a region of it.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ScreenshotArgs {
    /// The PC: its name or its id from list_pcs.
    pub pc: String,
    /// The monitor's index from list_monitors.
    pub monitor: u16,
    /// For a region only: its left edge, in pixels from the monitor's left edge. Default 0.
    #[serde(default)]
    pub x: Option<u32>,
    /// For a region only: its top edge, in pixels from the monitor's top edge. Default 0.
    #[serde(default)]
    pub y: Option<u32>,
    /// For a region only: its width in pixels. Default: to the monitor's right edge.
    #[serde(default)]
    pub width: Option<u32>,
    /// For a region only: its height in pixels. Default: to the monitor's bottom edge.
    #[serde(default)]
    pub height: Option<u32>,
}

/// One window of a PC.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct WindowArgs {
    /// The PC: its name or its id from list_pcs.
    pub pc: String,
    /// The window's id from list_windows.
    pub window: u64,
}

/// Where to move the pointer.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct MoveArgs {
    /// The PC: its name or its id from list_pcs.
    pub pc: String,
    /// The monitor's index from list_monitors.
    pub monitor: u16,
    /// Pixels from the monitor's left edge.
    pub x: u32,
    /// Pixels from the monitor's top edge.
    pub y: u32,
}

/// A mouse button.
#[derive(Debug, Clone, Copy, Default, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ButtonArg {
    /// The primary button.
    #[default]
    Left,
    /// The secondary button.
    Right,
    /// The wheel button.
    Middle,
    /// The browser's back button.
    Back,
    /// The browser's forward button.
    Forward,
}

impl From<ButtonArg> for Button {
    fn from(button: ButtonArg) -> Self {
        match button {
            ButtonArg::Left => Self::Left,
            ButtonArg::Right => Self::Right,
            ButtonArg::Middle => Self::Middle,
            ButtonArg::Back => Self::Back,
            ButtonArg::Forward => Self::Forward,
        }
    }
}

/// A click.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ClickArgs {
    /// The PC: its name or its id from list_pcs.
    pub pc: String,
    /// The monitor's index from list_monitors.
    pub monitor: u16,
    /// Pixels from the monitor's left edge.
    pub x: u32,
    /// Pixels from the monitor's top edge.
    pub y: u32,
    /// The button: left (the default), right, middle, back or forward.
    #[serde(default)]
    pub button: ButtonArg,
    /// 1 for a click (the default), 2 for a double click, 3 for a triple click.
    pub clicks: Option<u8>,
}

/// A drag.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct DragArgs {
    /// The PC: its name or its id from list_pcs.
    pub pc: String,
    /// The monitor's index from list_monitors.
    pub monitor: u16,
    /// Where the button goes down: pixels from the monitor's left edge.
    pub from_x: u32,
    /// Where the button goes down: pixels from the monitor's top edge.
    pub from_y: u32,
    /// Where it comes up: pixels from the monitor's left edge.
    pub to_x: u32,
    /// Where it comes up: pixels from the monitor's top edge.
    pub to_y: u32,
    /// The button: left (the default), right or middle.
    #[serde(default)]
    pub button: ButtonArg,
}

/// A scroll.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ScrollArgs {
    /// The PC: its name or its id from list_pcs.
    pub pc: String,
    /// The monitor's index from list_monitors.
    pub monitor: u16,
    /// Pixels from the monitor's left edge.
    pub x: u32,
    /// Pixels from the monitor's top edge.
    pub y: u32,
    /// Wheel notches down; negative scrolls up.
    #[serde(default)]
    pub down: i32,
    /// Wheel notches right; negative scrolls left.
    #[serde(default)]
    pub right: i32,
}

/// Keys to press together.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct KeyArgs {
    /// The PC: its name or its id from list_pcs.
    pub pc: String,
    /// Key names joined by +, modifiers first, such as "ctrl+c", "alt+f4", "enter" or
    /// "win+r". Names: ctrl, shift, alt, win, enter, esc, tab, space, backspace, delete,
    /// insert, home, end, pageup, pagedown, up, down, left, right, f1 to f12, a to z, 0 to 9,
    /// and punctuation such as "-" or "/".
    pub keys: String,
}

/// Text to type.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct TypeArgs {
    /// The PC: its name or its id from list_pcs.
    pub pc: String,
    /// The text, typed as is, whatever the PC's keyboard layout.
    pub text: String,
}

/// Text or an image for the clipboard: exactly one of the two.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ClipboardArgs {
    /// The PC: its name or its id from list_pcs.
    pub pc: String,
    /// Text to put on that PC's clipboard, at most 512 KiB.
    #[serde(default)]
    pub text: Option<String>,
    /// Or an image to put there instead: a PNG file, base64-encoded, at most 16 MiB
    /// decoded.
    #[serde(default)]
    pub image_png_base64: Option<String>,
}

/// A file to send.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct FileArgs {
    /// The PC to send it to: its name or its id from list_pcs.
    pub pc: String,
    /// The file's full path on the PC you run on (the one list_pcs marks this_pc).
    pub path: String,
}

/// One monitor, as `list_monitors` shows it.
#[derive(Debug, Serialize)]
struct MonitorView<'a> {
    index: usize,
    name: &'a str,
    width: u32,
    height: u32,
    primary: bool,
    /// Where it sits on the PC's desktop, for telling monitors apart.
    desktop_x: i32,
    desktop_y: i32,
}

/// One window, as `list_windows` shows it.
#[derive(Serialize)]
struct WindowView<'a> {
    /// The id screenshot_window and focus_window take.
    window: u64,
    title: &'a str,
    program: &'a str,
    focused: bool,
    monitor: u16,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

#[tool_router]
impl McpServer {
    /// A server that sends its calls to `relay`.
    #[must_use]
    pub fn new(relay: Arc<dyn Relay>) -> Self {
        Self {
            relay,
            tool_router: Self::tool_router(),
            started: Arc::new(AtomicBool::new(false)),
        }
    }

    #[tool(
        description = "List this PC and the PCs it is paired with: each one's id, name, \
        whether it is the PC you run on, and whether it is connected."
    )]
    async fn list_pcs(&self) -> Result<CallToolResult, ErrorData> {
        self.send(Call::ListPcs).await
    }

    #[tool(
        description = "List a PC's monitors: each one's index, name, size in pixels, and \
        whether it is the primary one."
    )]
    async fn list_monitors(
        &self,
        Parameters(PcArgs { pc }): Parameters<PcArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        self.act(pc, AgentAction::ListMonitors).await
    }

    #[tool(
        description = "List a PC's windows on screen, topmost first: each one's id \
        (window), title, program, whether it has the keyboard focus, and its rectangle as \
        the monitor it is mostly on and x, y, width and height in that monitor's pixels, cut \
        to that monitor. Pass the id to screenshot_window to see the window even where \
        others cover it, or to focus_window to bring it to the front. Needs the Screenshots \
        switch. Works on Windows and on Linux under X11; Wayland desktops don't let any \
        program list other programs' windows."
    )]
    async fn list_windows(
        &self,
        Parameters(PcArgs { pc }): Parameters<PcArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        self.act(pc, AgentAction::ListWindows).await
    }

    #[tool(
        description = "Take one screenshot of one monitor of a PC, as a PNG at the \
        monitor's own pixels. To see only part of it, give a region with x, y, width and \
        height in the monitor's pixels; any you leave out reach the monitor's edge. A \
        region's pixel (px, py) is the monitor's point (x + px, y + py) for the mouse tools."
    )]
    async fn screenshot(
        &self,
        Parameters(args): Parameters<ScreenshotArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let region = match Region::from_args(args.x, args.y, args.width, args.height) {
            Ok(region) => region,
            Err(e) => return Ok(failed(e.to_string())),
        };
        let call = Call::Act {
            pc: args.pc,
            action: AgentAction::Screenshot {
                monitor: args.monitor,
            },
        };
        let shot = match self.relay.call(call).await {
            Ok(Reply::Screenshot(shot)) => shot,
            Ok(reply) => return result(reply),
            Err(why) => return Ok(failed(why)),
        };
        let (png, about) = match region {
            None => (
                shot.png,
                format!(
                    "monitor {}: {} by {} pixels, the coordinates the mouse tools take",
                    args.monitor, shot.width, shot.height
                ),
            ),
            Some(region) => match crop(&shot.png, shot.width, shot.height, region) {
                Ok((png, cut)) => (
                    png,
                    format!(
                        "monitor {}, the region {cut} of its {} by {} pixels: add ({}, {}) \
                         to a point in this image for the mouse tools",
                        args.monitor, shot.width, shot.height, cut.left, cut.top
                    ),
                ),
                Err(e) => return Ok(failed(e.to_string())),
            },
        };
        Ok(CallToolResult::success(vec![
            ContentBlock::image(STANDARD.encode(&png), "image/png"),
            ContentBlock::text(about),
        ]))
    }

    #[tool(
        description = "Take one screenshot of one window of a PC, by its id from \
        list_windows: the window's own pixels, even where other windows cover it, as a PNG. \
        The answer says where the image lies, so a pixel of it maps to a point for the \
        mouse tools. A minimized window fails with \"window is minimized\": call \
        focus_window first. Needs the Screenshots switch. Works on Windows and on Linux \
        under X11, not on Wayland."
    )]
    async fn screenshot_window(
        &self,
        Parameters(WindowArgs { pc, window }): Parameters<WindowArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let call = Call::Act {
            pc,
            action: AgentAction::ScreenshotWindow { window },
        };
        let (shot, place) = match self.relay.call(call).await {
            Ok(Reply::WindowShot { shot, place }) => (shot, place),
            Ok(reply) => return result(reply),
            Err(why) => return Ok(failed(why)),
        };
        let about = format!(
            "window {window}: {} by {} pixels, its corner at ({}, {}) of monitor {}: add \
             ({}, {}) to a point in this image for the mouse tools on monitor {}",
            shot.width,
            shot.height,
            place.x,
            place.y,
            place.monitor,
            place.x,
            place.y,
            place.monitor
        );
        Ok(CallToolResult::success(vec![
            ContentBlock::image(STANDARD.encode(&shot.png), "image/png"),
            ContentBlock::text(about),
        ]))
    }

    #[tool(
        description = "Bring a window of a PC to the front with the keyboard focus, by its \
        id from list_windows, restoring it first if it is minimized, so key_press and \
        type_text reach it. An act like a click: needs the Mouse switch, and the user sees \
        the banner. Works on Windows and on Linux under X11, not on Wayland."
    )]
    async fn focus_window(
        &self,
        Parameters(WindowArgs { pc, window }): Parameters<WindowArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        self.act(pc, AgentAction::FocusWindow { window }).await
    }

    #[tool(description = "Move the mouse pointer to a point on a monitor of a PC.")]
    async fn mouse_move(
        &self,
        Parameters(MoveArgs { pc, monitor, x, y }): Parameters<MoveArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let to = MonitorPoint { monitor, x, y };
        self.act(pc, AgentAction::MouseMove { to }).await
    }

    #[tool(
        description = "Click a mouse button at a point on a monitor of a PC. Set clicks to \
        2 for a double click."
    )]
    async fn mouse_click(
        &self,
        Parameters(args): Parameters<ClickArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let action = AgentAction::MouseClick {
            at: MonitorPoint {
                monitor: args.monitor,
                x: args.x,
                y: args.y,
            },
            button: args.button.into(),
            count: args.clicks.unwrap_or(1),
        };
        self.act(args.pc, action).await
    }

    #[tool(
        description = "Drag with a mouse button held, from one point on a monitor of a PC \
        to another."
    )]
    async fn mouse_drag(
        &self,
        Parameters(args): Parameters<DragArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let point = |x, y| MonitorPoint {
            monitor: args.monitor,
            x,
            y,
        };
        let action = AgentAction::MouseDrag {
            from: point(args.from_x, args.from_y),
            to: point(args.to_x, args.to_y),
            button: args.button.into(),
        };
        self.act(args.pc, action).await
    }

    #[tool(
        description = "Turn the mouse wheel by whole notches at a point on a monitor of a \
        PC: down is positive, up negative."
    )]
    async fn scroll(
        &self,
        Parameters(args): Parameters<ScrollArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let (Some(dx), Some(dy)) = (
            args.right.checked_mul(WHEEL_NOTCH),
            args.down.checked_mul(-WHEEL_NOTCH),
        ) else {
            return Ok(failed("scroll by fewer notches"));
        };
        let action = AgentAction::Scroll {
            at: MonitorPoint {
                monitor: args.monitor,
                x: args.x,
                y: args.y,
            },
            // A wheel's positive dy turns away from the user, which scrolls the page up.
            wheel: Wheel { dx, dy },
        };
        self.act(args.pc, action).await
    }

    #[tool(
        description = "Press keys together on a PC, then release them, such as ctrl+c or \
        enter. For text, use type_text."
    )]
    async fn key_press(
        &self,
        Parameters(KeyArgs { pc, keys }): Parameters<KeyArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        match parse_chord(&keys) {
            Ok(keys) => self.act(pc, AgentAction::KeyPress { keys }).await,
            Err(e) => Ok(failed(e.to_string())),
        }
    }

    #[tool(description = "Type text on a PC, into whatever has the keyboard focus.")]
    async fn type_text(
        &self,
        Parameters(TypeArgs { pc, text }): Parameters<TypeArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let text = AgentText(text);
        self.act(pc, AgentAction::TypeText { text }).await
    }

    #[tool(
        description = "Put text, or a PNG image given as base64, on a PC's clipboard, \
        replacing what it held, to paste there with key_press ctrl+v. Any text and any \
        language works, unlike type_text. Give text or image_png_base64, not both."
    )]
    async fn set_clipboard(
        &self,
        Parameters(args): Parameters<ClipboardArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        match (args.text, args.image_png_base64) {
            (Some(text), None) => {
                let text = AgentText(text);
                self.act(args.pc, AgentAction::SetClipboard { text }).await
            }
            (None, Some(image)) => match STANDARD.decode(image.trim()) {
                Ok(png) => {
                    self.send(Call::SetClipboardImage { pc: args.pc, png })
                        .await
                }
                Err(e) => Ok(failed(format!("image_png_base64 isn't base64: {e}"))),
            },
            _ => Ok(failed("give either text or image_png_base64")),
        }
    }

    #[tool(
        description = "Send one file from the PC you run on to a PC's JControl landing \
        folder (its Downloads/JControl unless the user chose another). Waits until it \
        arrives, and says where. A file whose name is taken there lands as name (1).ext."
    )]
    async fn send_file(
        &self,
        Parameters(FileArgs { pc, path }): Parameters<FileArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        self.send(Call::SendFile { pc, path }).await
    }
}

impl McpServer {
    /// Tells the relay the client started, the first time only. A client on MCP's
    /// initialize lifecycle says so with `notifications/initialized`; one on the stateless
    /// lifecycle (2026-07-28 and later, as Claude Code now uses) never initializes, and
    /// names itself in each request's `_meta` instead, so its first request counts.
    fn start(&self, client_name: &str) {
        if !self.started.swap(true, Ordering::SeqCst) {
            Arc::clone(&self.relay).started(client_name);
        }
    }

    /// [`Self::start`] for a request: the client's name from the initialize handshake, or
    /// from the request's own `_meta`.
    fn start_on(&self, context: &RequestContext<RoleServer>) {
        if self.started.load(Ordering::SeqCst) {
            return;
        }
        let name = context
            .peer
            .peer_info()
            .map(|info| info.client_info.name.clone())
            .or_else(|| context.meta.client_info().map(|info| info.name))
            .unwrap_or_default();
        self.start(&name);
    }

    /// Sends one action for `pc`.
    async fn act(&self, pc: String, action: AgentAction) -> Result<CallToolResult, ErrorData> {
        self.send(Call::Act { pc, action }).await
    }

    /// Sends one call through the relay and turns its reply into a tool result.
    async fn send(&self, call: Call) -> Result<CallToolResult, ErrorData> {
        match self.relay.call(call).await {
            Ok(reply) => result(reply),
            Err(why) => Ok(failed(why)),
        }
    }
}

/// A tool error with this message.
fn failed(message: impl Into<String>) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(message)])
}

/// The tool result for a reply. The `screenshot` tool describes its own image; any other
/// tool answered with one gets it bare.
fn result(reply: Reply) -> Result<CallToolResult, ErrorData> {
    let ok = |text: String| Ok(CallToolResult::success(vec![ContentBlock::text(text)]));
    match reply {
        Reply::Done => ok("done".into()),
        Reply::Pcs(pcs) => ok(json(&pcs)?),
        Reply::Monitors(monitors) => ok(json(&monitor_views(&monitors.0))?),
        Reply::Windows(windows) => ok(json(&window_views(&windows))?),
        Reply::Screenshot(shot) | Reply::WindowShot { shot, .. } => Ok(CallToolResult::success(
            vec![ContentBlock::image(STANDARD.encode(&shot.png), "image/png")],
        )),
        Reply::Refused { pc, why } => Ok(failed(format!("{pc} refused: {why}"))),
        Reply::Failed(why) => Ok(failed(why)),
        Reply::FileSent(sent) => ok(if sent.exact {
            format!(
                "sent {} bytes to {}: it landed at {}",
                sent.bytes, sent.pc, sent.landed
            )
        } else {
            format!(
                "sent {} bytes to {}: it landed in {}",
                sent.bytes, sent.pc, sent.landed
            )
        }),
    }
}

fn monitor_views(monitors: &[Monitor]) -> Vec<MonitorView<'_>> {
    monitors
        .iter()
        .enumerate()
        .map(|(index, m)| MonitorView {
            index,
            name: &m.name,
            width: m.width,
            height: m.height,
            primary: m.primary,
            desktop_x: m.origin.x,
            desktop_y: m.origin.y,
        })
        .collect()
}

fn window_views(windows: &[AgentWindow]) -> Vec<WindowView<'_>> {
    windows
        .iter()
        .map(|w| WindowView {
            window: w.window,
            title: &w.title,
            program: &w.program,
            focused: w.focused,
            monitor: w.monitor,
            x: w.x,
            y: w.y,
            width: w.width,
            height: w.height,
        })
        .collect()
}

fn json<T: Serialize + ?Sized>(value: &T) -> Result<String, ErrorData> {
    serde_json::to_string_pretty(value)
        .map_err(|e| ErrorData::internal_error(format!("couldn't write the answer: {e}"), None))
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for McpServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("jcontrol", env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }

    async fn on_initialized(&self, context: NotificationContext<RoleServer>) {
        let name = context
            .peer
            .peer_info()
            .map(|info| info.client_info.name.clone())
            .unwrap_or_default();
        self.start(&name);
    }

    // `list_tools` and `call_tool` are `tool_handler`'s own, but first tell the relay the
    // client started, for a client that never sends `notifications/initialized`.
    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        self.start_on(&context);
        let cache_hints = context
            .protocol_version()
            .is_some_and(|version| version >= ProtocolVersion::V_2026_07_28);
        Ok(ListToolsResult {
            result_type: Some(ResultType::COMPLETE),
            tools: self.tool_router.list_all(),
            meta: None,
            next_cursor: None,
            ttl_ms: cache_hints.then_some(0),
            cache_scope: cache_hints.then_some(CacheScope::Public),
        })
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        self.start_on(&context);
        let call = ToolCallContext::new(self, request, context);
        self.tool_router.call(call).await
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::time::Duration;

    use jc_proto::msg::{AgentRefusal, Monitors, Orientation, Position, ScanCode, WindowPlace};
    use rmcp::model::{CallToolRequestParams, ClientCapabilities, ClientConfig};
    use rmcp::service::RunningService;
    use rmcp::{ClientHandler, RoleClient, ServiceExt as _};
    use serde_json::{Value, json};

    use super::*;
    use crate::relay::{PcInfo, Screenshot};

    /// How the fake relay answers a call.
    type Answer = Box<dyn Fn(&Call) -> Result<Reply, String> + Send + Sync>;

    /// A relay that records what it is sent and answers with `reply`.
    struct FakeRelay {
        started: Mutex<Option<String>>,
        calls: Mutex<Vec<Call>>,
        reply: Answer,
    }

    impl Relay for FakeRelay {
        fn started(self: Arc<Self>, client_name: &str) {
            *self.started.lock().expect("lock") = Some(client_name.to_owned());
        }

        fn call(&self, call: Call) -> BoxFuture<'_, Result<Reply, String>> {
            let reply = (self.reply)(&call);
            self.calls.lock().expect("lock").push(call);
            Box::pin(async move { reply })
        }
    }

    struct Client;

    impl ClientHandler for Client {
        fn get_info(&self) -> ClientConfig {
            ClientConfig::new(
                ClientCapabilities::default(),
                Implementation::new("claude-test", "1.0"),
            )
        }
    }

    async fn start(
        reply: impl Fn(&Call) -> Result<Reply, String> + Send + Sync + 'static,
    ) -> (Arc<FakeRelay>, RunningService<RoleClient, Client>) {
        let relay = Arc::new(FakeRelay {
            started: Mutex::new(None),
            calls: Mutex::new(Vec::new()),
            reply: Box::new(reply),
        });
        let (client_side, server_side) = tokio::io::duplex(1 << 20);
        let server = McpServer::new(Arc::clone(&relay) as Arc<dyn Relay>);
        tokio::spawn(async move {
            let running = server.serve(server_side).await.expect("server started");
            let _ = running.waiting().await;
        });
        let client = Client.serve(client_side).await.expect("client started");
        (relay, client)
    }

    async fn call(
        client: &RunningService<RoleClient, Client>,
        tool: &'static str,
        args: Value,
    ) -> CallToolResult {
        let Value::Object(args) = args else {
            panic!("arguments are an object");
        };
        client
            .call_tool(CallToolRequestParams::new(tool).with_arguments(args))
            .await
            .expect("answered")
    }

    fn text(result: &CallToolResult) -> String {
        result
            .content
            .iter()
            .filter_map(|c| c.as_text().map(|t| t.text.clone()))
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[tokio::test]
    async fn it_offers_exactly_the_twelve_tools() {
        let (_, client) = start(|_| Ok(Reply::Done)).await;
        let mut names: Vec<String> = client
            .list_all_tools()
            .await
            .expect("listed")
            .into_iter()
            .map(|t| t.name.into_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                "focus_window",
                "key_press",
                "list_monitors",
                "list_pcs",
                "list_windows",
                "mouse_click",
                "mouse_drag",
                "mouse_move",
                "screenshot",
                "screenshot_window",
                "scroll",
                "send_file",
                "set_clipboard",
                "type_text"
            ]
        );
    }

    #[tokio::test]
    async fn the_client_name_reaches_the_relay_once_it_has_started() {
        let (relay, _client) = start(|_| Ok(Reply::Done)).await;
        for _ in 0..100 {
            if relay.started.lock().expect("lock").is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(
            relay.started.lock().expect("lock").as_deref(),
            Some("claude-test")
        );
    }

    /// The bug where no pairing prompt ever appeared from Claude Code: a client on MCP's
    /// stateless lifecycle never initializes, so the relay was never told it started and
    /// never asked to pair. Its first request now counts, with the name from its `_meta`.
    #[tokio::test]
    async fn a_client_that_never_initializes_starts_the_relay_on_its_first_request() {
        use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

        let relay = Arc::new(FakeRelay {
            started: Mutex::new(None),
            calls: Mutex::new(Vec::new()),
            reply: Box::new(|_| Ok(Reply::Done)),
        });
        let (client_side, server_side) = tokio::io::duplex(1 << 20);
        let server = McpServer::new(Arc::clone(&relay) as Arc<dyn Relay>);
        tokio::spawn(async move {
            let running = server.serve(server_side).await.expect("server started");
            let _ = running.waiting().await;
        });
        let (read, mut write) = tokio::io::split(client_side);
        let mut lines = BufReader::new(read).lines();
        let meta = json!({
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientCapabilities": {},
            "io.modelcontextprotocol/clientInfo": {"name": "claude-code", "version": "2.1"},
        });
        for (id, method, params) in [
            (1, "tools/list", json!({"_meta": meta})),
            (
                2,
                "tools/call",
                json!({"_meta": meta, "name": "list_pcs", "arguments": {}}),
            ),
        ] {
            let request = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
            write
                .write_all(format!("{request}\n").as_bytes())
                .await
                .expect("sent");
            let answer = lines.next_line().await.expect("read").expect("an answer");
            let answer: Value = serde_json::from_str(&answer).expect("JSON");
            assert_eq!(answer["id"], id, "{answer}");
            assert!(answer.get("result").is_some(), "{answer}");
        }
        assert_eq!(
            relay.started.lock().expect("lock").as_deref(),
            Some("claude-code")
        );
        assert_eq!(*relay.calls.lock().expect("lock"), [Call::ListPcs]);
    }

    #[tokio::test]
    async fn the_relay_is_told_the_client_started_once() {
        let starts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        struct Counting(Arc<std::sync::atomic::AtomicUsize>);
        impl Relay for Counting {
            fn started(self: Arc<Self>, _: &str) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
            fn call(&self, _: Call) -> BoxFuture<'_, Result<Reply, String>> {
                Box::pin(async { Ok(Reply::Done) })
            }
        }
        let (client_side, server_side) = tokio::io::duplex(1 << 20);
        let server = McpServer::new(Arc::new(Counting(Arc::clone(&starts))) as Arc<dyn Relay>);
        tokio::spawn(async move {
            let running = server.serve(server_side).await.expect("server started");
            let _ = running.waiting().await;
        });
        let client = Client.serve(client_side).await.expect("client started");
        client.list_all_tools().await.expect("listed");
        call(&client, "list_pcs", json!({})).await;
        assert_eq!(starts.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn each_tool_sends_its_action() {
        let (relay, client) = start(|_| Ok(Reply::Done)).await;
        call(&client, "list_monitors", json!({"pc": "Desk"})).await;
        call(
            &client,
            "mouse_move",
            json!({"pc": "Desk", "monitor": 1, "x": 5, "y": 6}),
        )
        .await;
        call(
            &client,
            "mouse_click",
            json!({"pc": "Desk", "monitor": 0, "x": 1, "y": 2}),
        )
        .await;
        call(
            &client,
            "mouse_click",
            json!({"pc": "Desk", "monitor": 0, "x": 1, "y": 2, "button": "right", "clicks": 2}),
        )
        .await;
        call(
            &client,
            "mouse_drag",
            json!({"pc": "Desk", "monitor": 0, "from_x": 1, "from_y": 2, "to_x": 3, "to_y": 4}),
        )
        .await;
        call(
            &client,
            "scroll",
            json!({"pc": "Desk", "monitor": 0, "x": 7, "y": 8, "down": 3}),
        )
        .await;
        call(
            &client,
            "key_press",
            json!({"pc": "Desk", "keys": "ctrl+c"}),
        )
        .await;
        let done = call(&client, "type_text", json!({"pc": "Desk", "text": "hi"})).await;
        assert_eq!(done.is_error, Some(false));
        assert_eq!(text(&done), "done");
        call(
            &client,
            "set_clipboard",
            json!({"pc": "Desk", "text": "größer"}),
        )
        .await;
        let image = call(
            &client,
            "set_clipboard",
            json!({"pc": "Desk", "image_png_base64": STANDARD.encode([0x89, b'P', b'N', b'G'])}),
        )
        .await;
        assert_eq!(image.is_error, Some(false));
        let neither = call(&client, "set_clipboard", json!({"pc": "Desk"})).await;
        assert_eq!(neither.is_error, Some(true));
        let image_call = relay.calls.lock().expect("lock").pop();
        assert_eq!(
            image_call,
            Some(Call::SetClipboardImage {
                pc: "Desk".into(),
                png: vec![0x89, b'P', b'N', b'G'],
            })
        );
        let at = |monitor, x, y| MonitorPoint { monitor, x, y };
        let actions: Vec<AgentAction> = relay
            .calls
            .lock()
            .expect("lock")
            .iter()
            .map(|call| match call {
                Call::Act { pc, action } if pc == "Desk" => action.clone(),
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        assert_eq!(
            actions,
            [
                AgentAction::ListMonitors,
                AgentAction::MouseMove { to: at(1, 5, 6) },
                AgentAction::MouseClick {
                    at: at(0, 1, 2),
                    button: Button::Left,
                    count: 1
                },
                AgentAction::MouseClick {
                    at: at(0, 1, 2),
                    button: Button::Right,
                    count: 2
                },
                AgentAction::MouseDrag {
                    from: at(0, 1, 2),
                    to: at(0, 3, 4),
                    button: Button::Left
                },
                // Three notches down: the wheel turns towards the user.
                AgentAction::Scroll {
                    at: at(0, 7, 8),
                    wheel: Wheel {
                        dx: 0,
                        dy: -3 * WHEEL_NOTCH
                    }
                },
                AgentAction::KeyPress {
                    keys: vec![ScanCode(0x1D), ScanCode(0x2E)]
                },
                AgentAction::TypeText {
                    text: AgentText("hi".into())
                },
                AgentAction::SetClipboard {
                    text: AgentText("größer".into())
                },
            ]
        );
    }

    #[tokio::test]
    async fn send_file_names_the_path_and_says_where_it_landed() {
        let (relay, client) = start(|call| match call {
            Call::SendFile { .. } => Ok(Reply::FileSent(crate::relay::FileSent {
                pc: "Desk".into(),
                bytes: 42,
                landed: "D:\\Inbox".into(),
                exact: false,
            })),
            _ => Ok(Reply::Done),
        })
        .await;
        let sent = call(
            &client,
            "send_file",
            json!({"pc": "Desk", "path": "/home/me/notes.txt"}),
        )
        .await;
        assert_eq!(sent.is_error, Some(false));
        assert_eq!(text(&sent), "sent 42 bytes to Desk: it landed in D:\\Inbox");
        assert_eq!(
            relay.calls.lock().expect("lock").as_slice(),
            [Call::SendFile {
                pc: "Desk".into(),
                path: "/home/me/notes.txt".into()
            }]
        );
    }

    #[tokio::test]
    async fn a_bad_key_name_is_refused_before_any_call() {
        let (relay, client) = start(|_| Ok(Reply::Done)).await;
        let keys = call(
            &client,
            "key_press",
            json!({"pc": "Desk", "keys": "ctrl+banana"}),
        )
        .await;
        assert_eq!(keys.is_error, Some(true));
        assert!(text(&keys).contains("banana"));
        assert!(relay.calls.lock().expect("lock").is_empty());
    }

    #[tokio::test]
    async fn a_refusal_names_the_pc_and_its_switch() {
        let (_, client) = start(|_| {
            Ok(Reply::Refused {
                pc: "Desk".into(),
                why: AgentRefusal::KeyboardOff,
            })
        })
        .await;
        let refused = call(&client, "type_text", json!({"pc": "Desk", "text": "hi"})).await;
        assert_eq!(refused.is_error, Some(true));
        assert_eq!(
            text(&refused),
            "Desk refused: the \"Keyboard\" switch is off on that PC"
        );
    }

    #[tokio::test]
    async fn a_relay_failure_is_a_tool_error_the_agent_reads() {
        let (_, client) = start(|_| Err("JControl isn't running on this PC".into())).await;
        let failed = call(&client, "list_pcs", json!({})).await;
        assert_eq!(failed.is_error, Some(true));
        assert!(text(&failed).contains("isn't running"));
    }

    #[tokio::test]
    async fn a_screenshot_is_a_png_image_with_its_size() {
        let (_, client) = start(|_| {
            Ok(Reply::Screenshot(Screenshot {
                png: vec![0x89, b'P', b'N', b'G'],
                width: 1920,
                height: 1080,
            }))
        })
        .await;
        let shot = call(&client, "screenshot", json!({"pc": "Desk", "monitor": 1})).await;
        assert_eq!(shot.is_error, Some(false));
        let image = shot
            .content
            .iter()
            .find_map(|c| c.as_image())
            .expect("an image");
        assert_eq!(image.mime_type, "image/png");
        assert_eq!(image.data, STANDARD.encode([0x89, b'P', b'N', b'G']));
        assert!(text(&shot).contains("monitor 1: 1920 by 1080 pixels"));
    }

    /// A `width` by `height` RGB PNG.
    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = ::png::Encoder::new(&mut out, width, height);
        encoder.set_color(::png::ColorType::Rgb);
        encoder.set_depth(::png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("header");
        writer
            .write_image_data(&vec![9; (width * height * 3) as usize])
            .expect("pixels");
        writer.finish().expect("finished");
        out
    }

    #[tokio::test]
    async fn a_region_is_cut_from_the_monitor_and_says_where_it_lies() {
        let (relay, client) = start(|_| {
            Ok(Reply::Screenshot(Screenshot {
                png: png(64, 48),
                width: 64,
                height: 48,
            }))
        })
        .await;
        let shot = call(
            &client,
            "screenshot",
            json!({"pc": "Desk", "monitor": 0, "x": 10, "y": 20, "width": 100}),
        )
        .await;
        assert_eq!(shot.is_error, Some(false));
        let image = shot
            .content
            .iter()
            .find_map(|c| c.as_image())
            .expect("an image");
        let bytes = STANDARD.decode(&image.data).expect("base64");
        let info = ::png::Decoder::new(std::io::Cursor::new(bytes))
            .read_info()
            .expect("png")
            .info()
            .clone();
        assert_eq!((info.width, info.height), (54, 28));
        let about = text(&shot);
        assert!(about.contains("54 by 28 pixels from (10, 20)"), "{about}");
        assert!(about.contains("add (10, 20)"), "{about}");
        assert_eq!(
            relay.calls.lock().expect("lock").as_slice(),
            [Call::Act {
                pc: "Desk".into(),
                action: AgentAction::Screenshot { monitor: 0 },
            }]
        );
    }

    #[tokio::test]
    async fn a_region_off_the_monitor_or_empty_is_a_tool_error() {
        let (_, client) = start(|_| {
            Ok(Reply::Screenshot(Screenshot {
                png: png(8, 8),
                width: 8,
                height: 8,
            }))
        })
        .await;
        let outside = call(
            &client,
            "screenshot",
            json!({"pc": "Desk", "monitor": 0, "x": 8}),
        )
        .await;
        assert_eq!(outside.is_error, Some(true));
        assert!(text(&outside).contains("outside the monitor"));
        let empty = call(
            &client,
            "screenshot",
            json!({"pc": "Desk", "monitor": 0, "width": 0}),
        )
        .await;
        assert_eq!(empty.is_error, Some(true));
        assert!(text(&empty).contains("at least 1 pixel"));
    }

    #[tokio::test]
    async fn a_refused_screenshot_with_a_region_is_still_the_refusal() {
        let (_, client) = start(|_| {
            Ok(Reply::Refused {
                pc: "Desk".into(),
                why: AgentRefusal::ScreenshotsOff,
            })
        })
        .await;
        let refused = call(
            &client,
            "screenshot",
            json!({"pc": "Desk", "monitor": 0, "x": 1, "y": 1}),
        )
        .await;
        assert_eq!(refused.is_error, Some(true));
        assert!(text(&refused).contains("Desk refused"));
    }

    #[tokio::test]
    async fn windows_are_listed_as_json_in_monitor_pixels() {
        let (relay, client) = start(|_| {
            Ok(Reply::Windows(vec![AgentWindow {
                title: "Inbox".into(),
                program: "thunderbird".into(),
                focused: true,
                monitor: 1,
                x: 10,
                y: 20,
                width: 800,
                height: 600,
                window: 0x0003_04a2,
            }]))
        })
        .await;
        let listed: Value = serde_json::from_str(&text(
            &call(&client, "list_windows", json!({"pc": "Desk"})).await,
        ))
        .expect("json");
        assert_eq!(
            listed,
            json!([{
                "window": 197_794, "title": "Inbox", "program": "thunderbird", "focused": true,
                "monitor": 1, "x": 10, "y": 20, "width": 800, "height": 600
            }])
        );
        assert_eq!(
            relay.calls.lock().expect("lock").as_slice(),
            [Call::Act {
                pc: "Desk".into(),
                action: AgentAction::ListWindows,
            }]
        );
    }

    #[tokio::test]
    async fn a_window_screenshot_is_the_image_and_where_it_lies() {
        let (relay, client) = start(|_| {
            Ok(Reply::WindowShot {
                shot: Screenshot {
                    png: png(30, 20),
                    width: 30,
                    height: 20,
                },
                place: WindowPlace {
                    monitor: 1,
                    x: -8,
                    y: 40,
                },
            })
        })
        .await;
        let shot = call(
            &client,
            "screenshot_window",
            json!({"pc": "Desk", "window": 197_794}),
        )
        .await;
        assert_ne!(shot.is_error, Some(true));
        assert!(
            shot.content
                .iter()
                .any(|c| c.as_image().is_some_and(|i| i.mime_type == "image/png"))
        );
        let about = text(&shot);
        assert!(about.contains("30 by 20 pixels"), "{about}");
        assert!(about.contains("add (-8, 40)"), "{about}");
        assert!(about.contains("monitor 1"), "{about}");
        assert_eq!(
            relay.calls.lock().expect("lock").as_slice(),
            [Call::Act {
                pc: "Desk".into(),
                action: AgentAction::ScreenshotWindow { window: 197_794 },
            }]
        );
    }

    #[tokio::test]
    async fn a_minimized_window_screenshot_fails_and_focus_is_one_act() {
        let (relay, client) = start(|call| {
            Ok(match call {
                Call::Act {
                    action: AgentAction::ScreenshotWindow { .. },
                    ..
                } => Reply::Failed("window is minimized".into()),
                _ => Reply::Done,
            })
        })
        .await;
        let shot = call(
            &client,
            "screenshot_window",
            json!({"pc": "Desk", "window": 5}),
        )
        .await;
        assert_eq!(shot.is_error, Some(true));
        assert_eq!(text(&shot), "window is minimized");
        let focused = call(&client, "focus_window", json!({"pc": "Desk", "window": 5})).await;
        assert_ne!(focused.is_error, Some(true));
        assert_eq!(
            relay.calls.lock().expect("lock").last(),
            Some(&Call::Act {
                pc: "Desk".into(),
                action: AgentAction::FocusWindow { window: 5 },
            })
        );
    }

    #[tokio::test]
    async fn pcs_and_monitors_are_listed_as_json() {
        let (_, client) = start(|call| {
            Ok(match call {
                Call::ListPcs => Reply::Pcs(vec![PcInfo {
                    id: "5B20 E7D1".into(),
                    name: "Desk".into(),
                    this_pc: true,
                    online: true,
                }]),
                _ => Reply::Monitors(Monitors(vec![Monitor {
                    name: "DELL U2720Q".into(),
                    origin: Position { x: -2560, y: 0 },
                    width: 2560,
                    height: 1440,
                    orientation: Orientation::Landscape,
                    primary: false,
                    scale_percent: 100,
                }])),
            })
        })
        .await;
        let pcs: Value =
            serde_json::from_str(&text(&call(&client, "list_pcs", json!({})).await)).expect("json");
        assert_eq!(
            pcs,
            json!([{"id": "5B20 E7D1", "name": "Desk", "this_pc": true, "online": true}])
        );
        let monitors: Value = serde_json::from_str(&text(
            &call(&client, "list_monitors", json!({"pc": "Desk"})).await,
        ))
        .expect("json");
        assert_eq!(
            monitors,
            json!([{"index": 0, "name": "DELL U2720Q", "width": 2560, "height": 1440,
                    "primary": false, "desktop_x": -2560, "desktop_y": 0}])
        );
    }
}
