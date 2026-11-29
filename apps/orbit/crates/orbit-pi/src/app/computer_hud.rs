//! The small always-on-top window shown while the agent controls the desktop.
//!
//! Source: OpenAI Codex Computer Use exposes a separate 332×265
//! `Computer Use Controls` window (observed on this host via
//! `agent-desktop list-windows`) and a presentation-only software cursor.
//! `agent-desktop` already owns the cursor/ripple; this file adds the HIQ
//! equivalent of the control window on GPUI's non-activating
//! `WindowKind::PopUp` (`apps/orbit/vendor/gpui/src/platform/mac/window.rs:622`,
//! `NSWindowStyleMaskNonactivatingPanel`) so opening it never steals focus from
//! the app being controlled.
//!
//! The window is driven by the transcript's own `tool_execution_*` events,
//! not a private IPC channel: the app already knows which desktop tool is
//! running and what app it targeted, so there is no second source of truth.

use std::{
    collections::HashMap,
    path::PathBuf,
    process::{Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{
    div, img, point, px, size, App, AppContext, Bounds, ClickEvent, Context, FontWeight, Image,
    ImageFormat, ImageSource, InteractiveElement, IntoElement, MouseButton, ObjectFit,
    ParentElement, Render, Styled, StyledImage, WeakEntity, Window, WindowBackgroundAppearance,
    WindowBounds, WindowHandle, WindowKind, WindowOptions,
};
use serde_json::Value;

use crate::theme::{
    self,
    tokens::{ButtonSize, DynamicSpacing, Radius, TextSize},
};
use crate::ui::button::{Button, ButtonVariant};
use crate::ui::icon::icon;

/// Mirrors the Codex control window's observed 332×265 frame.
const HUD_WIDTH: f32 = 332.;
const HUD_HEIGHT: f32 = 265.;
/// A screenshot is ~1–2 MP; one per action keeps the preview current without
/// asking `screencapture` to run in a tight loop while a model streams calls.
const PREVIEW_INTERVAL: Duration = Duration::from_millis(700);

#[derive(Debug, Clone)]
pub(super) struct HudState {
    pub app: String,
    pub window_title: Option<String>,
    pub action: String,
    pub active: bool,
    pub failed: bool,
}

#[derive(Default)]
pub(super) struct ComputerHud {
    pub state: Option<HudState>,
    pub window: Option<WindowHandle<ComputerHudView>>,
    pub last_app: Option<String>,
    pub last_window_id: Option<String>,
    pub image: Option<Arc<Image>>,
    pub last_capture: Option<Instant>,
    pub capture_in_flight: bool,
    pub opening: bool,
    /// Dima's temporary MCP binding rewrites HIQ's tool names to
    /// `mcp_temporary_<binding>_<hash>`. The hash is not a stable identifier,
    /// so the first result teaches us which desktop command that name belongs
    /// to; later calls can then open/update the HUD on `tool_execution_start`
    /// instead of waiting for the result envelope.
    pub tool_commands: HashMap<String, String>,
}

pub(super) struct ComputerHudView {
    state: HudState,
    image: Option<Arc<Image>>,
    app: Option<WeakEntity<super::OrbitApp>>,
    stopping: bool,
}

impl ComputerHudView {
    fn new(
        app: Option<WeakEntity<super::OrbitApp>>,
        state: HudState,
        image: Option<Arc<Image>>,
    ) -> Self {
        Self {
            state,
            image,
            app,
            stopping: false,
        }
    }

    fn set(&mut self, state: HudState, image: Option<Arc<Image>>, cx: &mut Context<Self>) {
        self.state = state;
        self.image = image;
        cx.notify();
    }
}

impl Render for ComputerHudView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme::get(cx);
        let subtitle = match self.state.window_title.as_deref() {
            Some(title) if !title.is_empty() && title != self.state.app => {
                format!("{} · {title}", self.state.app)
            }
            _ => self.state.app.clone(),
        };
        let dot = if self.state.failed {
            theme.error
        } else if self.state.active {
            theme.success
        } else {
            theme.text_muted
        };
        let stop_label = if self.stopping {
            tr!("computer_hud.stopping")
        } else {
            tr!("computer_hud.stop")
        };
        let weak_view = cx.entity().downgrade();
        let weak_app = self.app.clone();

        div().size_full().p(px(8.)).child(
            div()
                .size_full()
                .rounded(Radius::XLarge.px(&theme))
                .border_1()
                .border_color(theme.border_strong)
                .bg(theme.surface_elevated)
                .shadow(crate::theme::tokens::ElevationIndex::ModalSurface.shadow(&theme))
                .overflow_hidden()
                .flex()
                .flex_col()
                .child(
                    div()
                        .h(px(40.))
                        .px(DynamicSpacing::Base12.px(&theme))
                        .flex()
                        .items_center()
                        .gap(DynamicSpacing::Base08.px(&theme))
                        .on_mouse_down(MouseButton::Left, |_, window, _| {
                            window.start_window_move()
                        })
                        .child(icon(
                            "icons/monitor.svg",
                            TextSize::Default.px(&theme),
                            theme.accent_text,
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .text_size(TextSize::Small.px(&theme))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text_primary)
                                        .child(if self.state.active {
                                            tr!("computer_hud.title")
                                        } else {
                                            tr!("computer_hud.title_idle")
                                        }),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(TextSize::XSmall.px(&theme))
                                        .text_color(theme.text_muted)
                                        .child(subtitle),
                                ),
                        )
                        .child(
                            div()
                                .size(px(7.))
                                .rounded_full()
                                .bg(dot)
                                .flex_none(),
                        ),
                )
                .child(
                    div()
                        .relative()
                        .h(px(150.))
                        .w_full()
                        .bg(theme.background)
                        .overflow_hidden()
                        .child(match self.image.as_ref() {
                            Some(image) => img(ImageSource::Image(image.clone()))
                                .size_full()
                                .object_fit(ObjectFit::Cover)
                                .into_any_element(),
                            None => div()
                                .size_full()
                                .flex()
                                .flex_col()
                                .items_center()
                                .justify_center()
                                .gap(DynamicSpacing::Base06.px(&theme))
                                .child(icon(
                                    "icons/monitor.svg",
                                    px(28.),
                                    theme.text_disabled,
                                ))
                                .child(
                                    div()
                                        .text_size(TextSize::XSmall.px(&theme))
                                        .text_color(theme.text_muted)
                                        .child(tr!("computer_hud.preview_pending")),
                                )
                                .into_any_element(),
                        })
                        .child(
                            div()
                                .absolute()
                                .left(px(10.))
                                .bottom(px(10.))
                                .px(DynamicSpacing::Base08.px(&theme))
                                .py(DynamicSpacing::Base04.px(&theme))
                                .rounded_full()
                                .border_1()
                                .border_color(theme.hairline())
                                .bg(theme.surface_elevated)
                                .text_size(TextSize::XSmall.px(&theme))
                                .text_color(if self.state.failed {
                                    theme.error
                                } else {
                                    theme.text_primary
                                })
                                .child(self.state.action.clone()),
                        ),
                )
                .child(
                    div()
                        .h(px(54.))
                        .px(DynamicSpacing::Base12.px(&theme))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(DynamicSpacing::Base08.px(&theme))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(TextSize::XSmall.px(&theme))
                                .text_color(theme.text_muted)
                                .child(tr!("computer_hud.footer")),
                        )
                        .child(Button::new("computer-hud-stop", ButtonVariant::Danger)
                            .size(ButtonSize::Default)
                            .icon("icons/stop-square.svg")
                            .label(stop_label)
                            .loading(self.stopping)
                            .on_click(&theme, move |_: &ClickEvent, _, cx: &mut App| {
                                let _ = weak_view.update(cx, |view, cx| {
                                    view.stopping = true;
                                    cx.notify();
                                });
                                if let Some(app) = weak_app.as_ref().and_then(|app| app.upgrade()) {
                                    let _ = app.update(cx, |app, cx| app.request_abort(cx));
                                }
                            })),
                ),
        )
    }
}

impl super::OrbitApp {
    pub(super) fn on_computer_tool_start(
        &mut self,
        value: &Value,
        cx: &mut Context<Self>,
    ) {
        let Some(tool_name) = value
            .get("toolName")
            .and_then(Value::as_str)
        else {
            return;
        };
        let tool = computer_tool(tool_name)
            .map(str::to_string)
            .or_else(|| self.computer_hud.tool_commands.get(tool_name).cloned())
            // Once the HUD is already open, an unrecognised temporary name can
            // still update the visible action from its arguments. This is not
            // used for the first open: without a result we cannot distinguish
            // an agent-desktop call from another MCP server's similarly-shaped
            // arguments.
            .or_else(|| {
                self.computer_hud.state.as_ref()?;
                infer_tool_from_args(value.get("args")).map(str::to_string)
            });
        let Some(tool) = tool else {
            return;
        };
        let args = value.get("args");
        if let Some(app) = args
            .and_then(|args| args.get("app"))
            .and_then(Value::as_str)
            .filter(|app| !app.trim().is_empty())
        {
            self.computer_hud.last_app = Some(app.to_string());
        }
        let app = self
            .computer_hud
            .last_app
            .clone()
            .unwrap_or_else(|| tr!("capabilities.computer"));
        self.computer_hud.state = Some(HudState {
            app,
            window_title: None,
            action: action_label(&tool, args),
            active: true,
            failed: false,
        });
        self.sync_computer_hud(cx);
        if tool != "desktop_snapshot" {
            self.capture_computer_preview(cx);
        }
    }

    pub(super) fn on_computer_tool_end(&mut self, value: &Value, cx: &mut Context<Self>) {
        let tool_name = value.get("toolName").and_then(Value::as_str);
        let command = match tool_name {
            // Dima's temporary MCP names start with `mcp_`; HIQ's canonical
            // names start with `mcp__`. Keep envelope detection inside MCP so
            // an ordinary shell tool that prints JSON cannot open the HUD.
            Some(name) if name.starts_with("mcp") => desktop_command(value),
            _ => None,
        };
        let tool = tool_name
            .and_then(computer_tool)
            .map(str::to_string)
            .or_else(|| {
                tool_name.and_then(|name| self.computer_hud.tool_commands.get(name).cloned())
            })
            .or_else(|| {
                command
                    .as_deref()
                    .and_then(desktop_tool_for_command)
                    .map(str::to_string)
            });
        let Some(tool) = tool else {
            return;
        };
        if let (Some(name), Some(command)) = (tool_name, command.as_deref()) {
            if let Some(canonical) = desktop_tool_for_command(command) {
                self.computer_hud
                    .tool_commands
                    .insert(name.to_string(), canonical.to_string());
            }
        }
        let failed = value
            .get("isError")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            || desktop_envelope(value)
                .as_ref()
                .and_then(|envelope| envelope.get("ok").and_then(Value::as_bool))
                .is_some_and(|ok| !ok);
        if tool == "desktop_snapshot" {
            if let Some((app, window_id)) = snapshot_identity(value) {
                self.computer_hud.last_app = Some(app.clone());
                if let Some(state) = self.computer_hud.state.as_mut() {
                    state.app = app;
                }
                if let Some(window_id) = window_id {
                    self.computer_hud.last_window_id = Some(window_id);
                }
            }
        }
        // A real Dima session may not expose the canonical HIQ tool name. The
        // result envelope is still stable, so create the HUD from it. This is
        // what makes the first desktop action visible even when the tool name
        // is `mcp_temporary_<binding>_<hash>`.
        if self.computer_hud.state.is_none() {
            let app = self
                .computer_hud
                .last_app
                .clone()
                .unwrap_or_else(|| tr!("capabilities.computer"));
            self.computer_hud.state = Some(HudState {
                app,
                window_title: None,
                action: if failed {
                    tr!("computer_hud.failed")
                } else {
                    tr!("computer_hud.waiting")
                },
                active: false,
                failed,
            });
        }
        if let Some(state) = self.computer_hud.state.as_mut() {
            state.active = false;
            state.failed = failed;
            state.action = if failed {
                tr!("computer_hud.failed")
            } else {
                tr!("computer_hud.waiting")
            };
        }
        self.sync_computer_hud(cx);
        self.capture_computer_preview(cx);
    }

    /// The HUD lives for the current agent run, not for one tool call: the
    /// model may read a file or think between two desktop actions, and the
    /// stop control should stay reachable the whole time.
    pub(super) fn tick_computer_hud(&mut self, cx: &mut Context<Self>) {
        if self.computer_hud.state.is_some() && !self.is_running() {
            self.hide_computer_hud(cx);
        }
    }

    fn sync_computer_hud(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.computer_hud.state.clone() else {
            self.hide_computer_hud(cx);
            return;
        };
        let image = self.computer_hud.image.clone();
        if let Some(window) = self.computer_hud.window {
            let updated = window
                .update(cx, |view, _, cx| view.set(state.clone(), image.clone(), cx))
                .is_ok();
            if updated {
                return;
            }
            self.computer_hud.window = None;
        }
        if self.computer_hud.opening {
            return;
        }
        self.computer_hud.opening = true;
        // Opening a window while the shell itself is being updated can
        // re-enter that update (main_window.rs notes the same for tray
        // windows). Hand the open to a fresh update on the next turn.
        cx.spawn(async move |this, cx| {
            gpui::Timer::after(Duration::ZERO).await;
            let _ = this.update(cx, |app, cx| {
                app.computer_hud.opening = false;
                let Some(state) = app.computer_hud.state.clone() else {
                    return;
                };
                let image = app.computer_hud.image.clone();
                if let Some(window) = open_hud_window(cx, state, image) {
                    app.computer_hud.window = Some(window);
                }
            });
        })
        .detach();
    }

    pub(super) fn hide_computer_hud(&mut self, cx: &mut Context<Self>) {
        if let Some(window) = self.computer_hud.window.take() {
            let _ = window.update(cx, |_, window, _| window.remove_window());
        }
        self.computer_hud.state = None;
        self.computer_hud.image = None;
        self.computer_hud.capture_in_flight = false;
        self.computer_hud.opening = false;
    }

    fn capture_computer_preview(&mut self, cx: &mut Context<Self>) {
        let Some(window_id) = self.computer_hud.last_window_id.clone() else {
            return;
        };
        if self.computer_hud.capture_in_flight {
            return;
        }
        if self
            .computer_hud
            .last_capture
            .is_some_and(|at| at.elapsed() < PREVIEW_INTERVAL)
        {
            return;
        }
        let Some(binary) = find_agent_desktop() else {
            return;
        };
        self.computer_hud.capture_in_flight = true;
        self.computer_hud.last_capture = Some(Instant::now());
        let path = std::env::temp_dir().join(format!(
            "hiq-computer-preview-{}.png",
            std::process::id()
        ));
        let capture_path = path.clone();
        cx.spawn(async move |this, cx| {
            let capture = cx.background_executor().spawn(async move {
                Command::new(binary)
                    .args(["screenshot", "--window-id", &window_id])
                    .arg(&capture_path)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .output()
            });
            let image = match capture.await {
                Ok(output) if output.status.success() => thumbnail_bytes(&path)
                    .map(|bytes| Arc::new(Image::from_bytes(ImageFormat::Png, bytes))),
                _ => None,
            };
            let _ = this.update(cx, |app, cx| {
                app.computer_hud.capture_in_flight = false;
                // A failed capture clears the last frame rather than leaving
                // a stale window on screen and implying it is still current.
                app.computer_hud.image = image;
                app.sync_computer_hud(cx);
            });
        })
        .detach();
    }
}

fn open_hud_window(
    cx: &mut Context<super::OrbitApp>,
    state: HudState,
    image: Option<Arc<Image>>,
) -> Option<WindowHandle<ComputerHudView>> {
    let display = cx.primary_display()?;
    let bounds = display.bounds();
    let x = bounds.origin.x + (bounds.size.width - px(HUD_WIDTH)) / 2.0;
    let y = bounds.origin.y + px(28.);
    let app = cx.entity().downgrade();
    let view = cx.new(|_| ComputerHudView::new(Some(app), state, image));
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(x, y),
                size(px(HUD_WIDTH), px(HUD_HEIGHT)),
            ))),
            titlebar: None,
            focus: false,
            show: true,
            kind: WindowKind::PopUp,
            is_movable: true,
            is_resizable: false,
            is_minimizable: false,
            display_id: Some(display.id()),
            window_background: WindowBackgroundAppearance::Transparent,
            app_id: Some("dev.hiq.dima".into()),
            ..Default::default()
        },
        |_, _| view,
    )
    .ok()
}

fn find_agent_desktop() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("HIQ_AGENT_DESKTOP_BIN").map(PathBuf::from) {
        if path.is_file() {
            return Some(path);
        }
    }
    let executable = std::env::current_exe().ok()?;
    let directory = executable.parent()?;
    for candidate in [
        directory.join("agent-desktop"),
        directory.join("../Resources/bin/agent-desktop"),
        directory.join("../../Resources/bin/agent-desktop"),
    ] {
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|dir| dir.join("agent-desktop"))
            .find(|path| path.is_file())
    })
}

/// Decode and downscale off the UI thread. A Retina window is several
/// megapixels; keeping the full PNG in GPU memory for a 300px preview would
/// make every desktop action cost tens of MB.
fn thumbnail_bytes(path: &std::path::Path) -> Option<Vec<u8>> {
    let decoded = image::open(path).ok()?;
    let thumb = decoded.thumbnail(640, 360);
    let mut bytes = std::io::Cursor::new(Vec::new());
    thumb.write_to(&mut bytes, image::ImageFormat::Png).ok()?;
    Some(bytes.into_inner())
}

/// Pi names MCP tools `mcp__<server>__<tool>`. Only HIQ's own desktop tools
/// drive the HUD; a user MCP server with a similar name must not.
fn computer_tool(name: &str) -> Option<&str> {
    let rest = name.strip_prefix("mcp__")?;
    let (server, tool) = rest.split_once("__")?;
    (server == "hiq-tools"
        && matches!(
            tool,
            "desktop_snapshot" | "desktop_click" | "desktop_type" | "desktop_press"
        ))
    .then_some(tool)
}

/// Read the stable agent-desktop command from a `tool_execution_end` payload.
///
/// HIQ's canonical MCP name is rewritten by Dima's temporary binding, but the
/// MCP text payload is agent-desktop's public envelope:
/// `{"version":"2.6","ok":true,"command":"snapshot",...}`. Error envelopes
/// nest the same JSON under `error.detail`. Both shapes are present in the
/// real session log at
/// `~/Library/Application Support/HIQ/dima/agent/sessions/`.
fn desktop_command(value: &Value) -> Option<String> {
    desktop_envelope(value)
        .as_ref()
        .and_then(|envelope| envelope.get("command").and_then(Value::as_str))
        .map(str::to_string)
}

/// Return the agent-desktop envelope carried by the MCP text result.
///
/// `pi_tool_result` normalizes the MCP content to an array, but accept a
/// plain string too so this stays correct for older bridge versions and
/// persisted transcript rows.
fn desktop_envelope(value: &Value) -> Option<Value> {
    let result = value.get("result")?;
    if let Some(details) = result.get("details") {
        if details.get("command").and_then(Value::as_str).is_some() {
            return Some(details.clone());
        }
    }
    let content = result.get("content")?;
    if let Some(text) = content.as_str() {
        return parse_agent_desktop_envelope(text);
    }
    content.as_array()?.iter().find_map(|block| {
        let text = block.get("text").and_then(Value::as_str)?;
        parse_agent_desktop_envelope(text)
    })
}

fn parse_agent_desktop_envelope(text: &str) -> Option<Value> {
    let parsed: Value = serde_json::from_str(text).ok()?;
    if parsed.get("command").and_then(Value::as_str).is_some() {
        return Some(parsed);
    }
    let detail = parsed.pointer("/error/detail").and_then(Value::as_str)?;
    let nested: Value = serde_json::from_str(detail).ok()?;
    nested.get("command").and_then(Value::as_str)?;
    Some(nested)
}

fn desktop_tool_for_command(command: &str) -> Option<&'static str> {
    match command {
        "snapshot" => Some("desktop_snapshot"),
        "click" => Some("desktop_click"),
        "type" => Some("desktop_type"),
        "press" | "keys" | "key" => Some("desktop_press"),
        _ => None,
    }
}

fn infer_tool_from_args(args: Option<&Value>) -> Option<&'static str> {
    let args = args?;
    if args.get("keys").and_then(Value::as_str).is_some() {
        Some("desktop_press")
    } else if args.get("text").and_then(Value::as_str).is_some() {
        Some("desktop_type")
    } else if args.get("ref_id").and_then(Value::as_str).is_some() {
        Some("desktop_click")
    } else if args.get("app").and_then(Value::as_str).is_some() {
        Some("desktop_snapshot")
    } else {
        None
    }
}

fn action_label(tool: &str, args: Option<&Value>) -> String {
    match tool {
        "desktop_snapshot" => tr!("computer_hud.reading"),
        "desktop_click" => tr!("computer_hud.clicking"),
        "desktop_type" => tr!("computer_hud.typing"),
        "desktop_press" => tr!(
            "computer_hud.pressing",
            keys = args
                .and_then(|args| args.get("keys"))
                .and_then(Value::as_str)
                .unwrap_or("…")
        ),
        other => other
            .strip_prefix("desktop_")
            .unwrap_or(other)
            .replace('_', " "),
    }
}

/// `desktop_snapshot` returns agent-desktop's envelope as MCP text. The app
/// needs its `window.id` to capture the same window in the HUD preview.
fn snapshot_identity(value: &Value) -> Option<(String, Option<String>)> {
    let text = value
        .get("result")?
        .get("content")?
        .as_array()?
        .iter()
        .find_map(|block| block.get("text").and_then(Value::as_str))?;
    let parsed: Value = serde_json::from_str(text).ok()?;
    let data = parsed.get("data").unwrap_or(&parsed);
    let app = data.get("app").and_then(Value::as_str)?.to_string();
    let window_id = data
        .pointer("/window/id")
        .and_then(Value::as_str)
        .map(str::to_string);
    Some((app, window_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{Theme, ThemeId};
    use gpui::{
        point, px, size, Bounds, TestAppContext, WindowBounds, WindowOptions,
    };
    use serde_json::json;

    #[test]
    fn only_hiq_desktop_tools_drive_the_hud() {
        assert_eq!(
            computer_tool("mcp__hiq-tools__desktop_click"),
            Some("desktop_click")
        );
        assert_eq!(computer_tool("mcp__other__desktop_click"), None);
        assert_eq!(computer_tool("bash"), None);
    }

    #[test]
    fn a_temporary_tool_name_is_identified_by_its_result_envelope() {
        let value = json!({
            "toolName": "mcp_temporary_54a49_5ZuO_StIMGJArKnEAOS4CTGkipqdQNMohsMMQu_81AY",
            "result": {
                "content": [{
                    "type": "text",
                    "text": "{\"version\":\"2.6\",\"ok\":true,\"command\":\"snapshot\",\"data\":{\"app\":\"Safari\"}}"
                }]
            }
        });
        assert_eq!(desktop_command(&value).as_deref(), Some("snapshot"));
        assert_eq!(
            desktop_tool_for_command("snapshot"),
            Some("desktop_snapshot")
        );
    }

    #[test]
    fn an_agent_desktop_error_still_exposes_its_command() {
        let detail = json!({
            "version": "2.6",
            "ok": false,
            "command": "type",
            "error": {"code": "ACTION_FAILED"}
        })
        .to_string();
        let text = json!({"error": {"detail": detail}, "ok": false}).to_string();
        let value = json!({
            "toolName": "mcp_temporary_54a49_Jt0yKwZwQ6cHqntYvG3eJEEoN39goC2e9zQCI2s4Zxo",
            "result": {"content": [{"type": "text", "text": text}]},
            "isError": false
        });
        assert_eq!(desktop_command(&value).as_deref(), Some("type"));
        assert_eq!(
            desktop_envelope(&value)
                .as_ref()
                .and_then(|envelope| envelope.get("ok").and_then(Value::as_bool)),
            Some(false)
        );
    }

    #[test]
    fn status_and_unknown_commands_do_not_drive_the_hud() {
        assert_eq!(desktop_tool_for_command("status"), None);
        assert_eq!(desktop_tool_for_command("browser_snapshot"), None);
        assert_eq!(
            infer_tool_from_args(Some(&json!({"keys": "cmd+s"}))),
            Some("desktop_press")
        );
        assert_eq!(
            infer_tool_from_args(Some(&json!({"text": "hello"}))),
            Some("desktop_type")
        );
        assert_eq!(
            infer_tool_from_args(Some(&json!({"ref_id": "@s1:e2"}))),
            Some("desktop_click")
        );
        assert_eq!(
            infer_tool_from_args(Some(&json!({"app": "Safari"}))),
            Some("desktop_snapshot")
        );
    }

    #[test]
    fn snapshot_identity_reads_the_envelope_window_id() {
        let value = json!({
            "result": {
                "content": [{
                    "type": "text",
                    "text": "{\"version\":\"2.6\",\"ok\":true,\"data\":{\"app\":\"Safari\",\"window\":{\"id\":\"w-42\",\"title\":\"Example\"}}}"
                }]
            }
        });
        let (app, window) = snapshot_identity(&value).expect("snapshot identity");
        assert_eq!(app, "Safari");
        assert_eq!(window.as_deref(), Some("w-42"));
    }

    #[test]
    fn an_error_snapshot_has_no_identity() {
        let value = json!({
            "result": {
                "content": [{"type": "text", "text": "{\"ok\":false,\"error\":{\"code\":\"DENIED\"}}"}]
            }
        });
        assert!(snapshot_identity(&value).is_none());
    }

    #[gpui::test]
    fn the_hud_view_renders(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_global(Theme::for_id(ThemeId::Orbit)));
        let view = cx.update(|cx| {
            cx.new(|_| {
                ComputerHudView::new(
                    None,
                    HudState {
                        app: "Safari".to_string(),
                        window_title: Some("Example".to_string()),
                        action: "点击元素".to_string(),
                        active: true,
                        failed: false,
                    },
                    None,
                )
            })
        });
        cx.update(|cx| {
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(HUD_WIDTH), px(HUD_HEIGHT)),
                    ))),
                    ..Default::default()
                },
                |_, _| view,
            )
            .expect("open the HUD window")
        });
    }

    #[gpui::test]
    fn a_desktop_snapshot_opens_and_run_end_closes_the_hud(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.set_global(Theme::for_id(ThemeId::Orbit));
            cx.set_global(crate::theme::AppearancePrefs::default());
            crate::bind_keys(cx);
        });
        let (app, cx) = cx.add_window_view(|_, cx| {
            let mut app = super::super::OrbitApp::new(cx);
            for dependency in &mut app.deps {
                dependency.installed = true;
            }
            app.setup_open = false;
            app.busy = true;
            app
        });
        app.update(cx, |app, cx| {
            app.on_computer_tool_start(
                &json!({
                    "toolName": "mcp__hiq-tools__desktop_snapshot",
                    "args": {"app": "Safari"}
                }),
                cx,
            );
        });
        cx.run_until_parked();
        app.update(cx, |app, _| {
            let state = app.computer_hud.state.as_ref().expect("HUD state");
            assert_eq!(state.app, "Safari");
            assert!(state.active);
            assert!(
                app.computer_hud.window.is_some(),
                "the HUD window should be open"
            );
        });

        app.update(cx, |app, cx| {
            app.busy = false;
            app.tick_computer_hud(cx);
        });
        app.update(cx, |app, _| {
            assert!(app.computer_hud.state.is_none());
            assert!(app.computer_hud.window.is_none());
        });
    }

    #[gpui::test]
    fn a_real_temporary_tool_result_opens_the_hud_and_teaches_the_next_start(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            cx.set_global(Theme::for_id(ThemeId::Orbit));
            cx.set_global(crate::theme::AppearancePrefs::default());
            crate::bind_keys(cx);
        });
        let (app, cx) = cx.add_window_view(|_, cx| {
            let mut app = super::super::OrbitApp::new(cx);
            for dependency in &mut app.deps {
                dependency.installed = true;
            }
            app.setup_open = false;
            app.busy = true;
            app
        });
        let tool_name = "mcp_temporary_54a49_5ZuO_StIMGJArKnEAOS4CTGkipqdQNMohsMMQu_81AY";
        app.update(cx, |app, cx| {
            app.on_computer_tool_end(
                &json!({
                    "toolName": tool_name,
                    "result": {
                        "content": [{
                            "type": "text",
                            "text": "{\"version\":\"2.6\",\"ok\":true,\"command\":\"snapshot\",\"data\":{\"app\":\"Safari\",\"window\":{\"id\":\"w-42\",\"title\":\"Example\"}}}"
                        }]
                    },
                    "isError": false
                }),
                cx,
            );
        });
        cx.run_until_parked();
        app.update(cx, |app, _| {
            let state = app.computer_hud.state.as_ref().expect("HUD state");
            assert_eq!(state.app, "Safari");
            assert_eq!(app.computer_hud.last_window_id.as_deref(), Some("w-42"));
            assert_eq!(
                app.computer_hud
                    .tool_commands
                    .get(tool_name)
                    .map(String::as_str),
                Some("desktop_snapshot")
            );
            assert!(
                app.computer_hud.window.is_some(),
                "the first temporary snapshot must open the HUD"
            );
        });

        // The next call has the same temporary name. Even with no args, the
        // cached mapping is enough to show the action before its result arrives.
        app.update(cx, |app, cx| {
            app.on_computer_tool_start(
                &json!({
                    "toolName": tool_name,
                    "args": {}
                }),
                cx,
            );
        });
        app.update(cx, |app, _| {
            let state = app.computer_hud.state.as_ref().expect("HUD state");
            assert!(state.active);
            assert_eq!(state.action, tr!("computer_hud.reading"));
        });

        // Dima uses a different temporary name for click. Once the HUD is
        // open, the arguments are enough to show the new action immediately.
        app.update(cx, |app, cx| {
            app.on_computer_tool_start(
                &json!({
                    "toolName": "mcp_temporary_54a49_Jt0yKwZwQ6cHqntYvG3eJEEoN39goC2e9zQCI2s4Zxo",
                    "args": {"ref_id": "@s1:e2"}
                }),
                cx,
            );
        });
        app.update(cx, |app, _| {
            let state = app.computer_hud.state.as_ref().expect("HUD state");
            assert_eq!(state.action, tr!("computer_hud.clicking"));
        });
    }
}
