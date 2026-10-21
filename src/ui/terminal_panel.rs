use std::path::PathBuf;
use std::process::Command;

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::*;

use crate::ui::{card, maximize_icon, minimize_icon, selectable_text};

actions!(terminal_panel, [ToggleTerminalFullscreen]);

/// Key context while the terminal panel can receive shortcuts.
pub const KEY_CONTEXT: &str = "Terminal";

/// Terminal prompt (>_) only; tight viewBox so strokes read larger inside the badge.
const TERMINAL_PROMPT_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="2 4 18 16" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><polyline points="4 17 10 11 4 5"/><line x1="12" x2="20" y1="19" y2="19"/></svg>"#;

pub enum TerminalPanelEvent {
    Close,
    /// Fullscreen toggled; Workspace should re-layout.
    ToggleFullscreen,
}

/// Bottom panel: simple line-oriented shell (output scroll + command input).
pub struct TerminalPanel {
    lines: Vec<SharedString>,
    input: Entity<InputState>,
    cwd: PathBuf,
    task: Option<Task<()>>,
    fullscreen: bool,
    scroll: ScrollHandle,
    _subscription: Subscription,
}

impl TerminalPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("输入命令…"));
        let subscription =
            cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.run_line(window, cx);
                }
            });
        Self {
            lines: Vec::new(),
            input,
            cwd: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            task: None,
            fullscreen: false,
            scroll: ScrollHandle::new(),
            _subscription: subscription,
        }
    }

    pub fn is_fullscreen(&self) -> bool {
        self.fullscreen
    }

    pub fn toggle_fullscreen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.fullscreen = !self.fullscreen;
        self.focus_input(window, cx);
        cx.emit(TerminalPanelEvent::ToggleFullscreen);
        cx.notify();
    }

    pub fn exit_fullscreen(&mut self, cx: &mut Context<Self>) {
        if !self.fullscreen {
            return;
        }
        self.fullscreen = false;
        cx.emit(TerminalPanelEvent::ToggleFullscreen);
        cx.notify();
    }

    pub fn focus_input(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    fn push_line(&mut self, line: impl Into<SharedString>) {
        self.lines.push(line.into());
    }

    fn push_output(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        for line in text.lines() {
            self.lines.push(line.to_string().into());
        }
    }

    fn scroll_to_end(&self) {
        self.scroll.scroll_to_bottom();
    }

    fn run_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.task.is_some() {
            return;
        }

        let cmd = self.input.read(cx).value().to_string();
        let cmd = cmd.trim().to_string();
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        if cmd.is_empty() {
            return;
        }

        self.push_line(format!("$ {cmd}"));

        if cmd == "clear" {
            self.lines.clear();
            cx.notify();
            return;
        }

        if let Some(rest) = cmd.strip_prefix("cd") {
            let rest = rest.trim();
            if rest.is_empty() {
                match std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
                    Some(home) => {
                        self.cwd = PathBuf::from(home);
                        self.push_line(self.cwd.display().to_string());
                    }
                    None => self.push_line("cd: HOME not set"),
                }
                self.scroll_to_end();
                cx.notify();
                return;
            }
            let target = {
                let path = PathBuf::from(rest);
                if path.is_absolute() {
                    path
                } else {
                    self.cwd.join(path)
                }
            };
            match target.canonicalize() {
                Ok(p) if p.is_dir() => {
                    self.cwd = p;
                    self.push_line(self.cwd.display().to_string());
                }
                Ok(_) => self.push_line(format!("cd: not a directory: {rest}")),
                Err(err) => self.push_line(format!("cd: {err}")),
            }
            self.scroll_to_end();
            cx.notify();
            return;
        }

        let cwd = self.cwd.clone();
        let cmd_for_sh = cmd.clone();
        let output = cx.background_spawn(async move {
            Command::new("sh")
                .arg("-c")
                .arg(&cmd_for_sh)
                .current_dir(&cwd)
                .output()
        });

        self.scroll_to_end();
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = output.await;
            _ = this.update(cx, |this, cx| {
                this.task = None;
                match result {
                    Ok(out) => {
                        let stdout = String::from_utf8_lossy(&out.stdout);
                        let stderr = String::from_utf8_lossy(&out.stderr);
                        this.push_output(&stdout);
                        this.push_output(&stderr);
                        if !out.status.success() {
                            match out.status.code() {
                                Some(code) => {
                                    this.push_line(format!("[exit {code}]"));
                                }
                                None => this.push_line("[terminated]"),
                            }
                        }
                    }
                    Err(err) => this.push_line(format!("error: {err}")),
                }
                this.scroll_to_end();
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl EventEmitter<TerminalPanelEvent> for TerminalPanel {}

impl Render for TerminalPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (border, muted) = (theme.border, theme.muted_foreground);
        let mono = theme.mono_font_family.clone();

        // Match ResultPanel TabBar (Underline + Medium): 36px row, tab-sized text.
        let header = h_flex()
            .h(px(36.))
            .items_center()
            .gap_1()
            .px_2()
            .border_b_1()
            .border_color(border)
            .child(
                div()
                    .size(px(16.))
                    .rounded(px(2.))
                    .bg(theme.border)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        Icon::default()
                            .data(TERMINAL_PROMPT_ICON)
                            .text_color(muted)
                            .w(px(10.))
                            .h(px(10.)),
                    ),
            )
            .child(
                selectable_text("terminal-title", "Terminal")
                    .text_sm()
                    .text_color(muted),
            )
            .child(div().flex_1())
            .child(
                Button::new("terminal-fullscreen")
                    .ghost()
                    .with_size(px(22.))
                    .p_0()
                    .icon(if self.fullscreen {
                        minimize_icon(muted)
                    } else {
                        maximize_icon(muted)
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.toggle_fullscreen(window, cx);
                    })),
            )
            .child(
                Button::new("close-terminal")
                    .ghost()
                    .with_size(px(22.))
                    .p_0()
                    .icon(Icon::new(IconName::Close).text_color(muted))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.exit_fullscreen(cx);
                        cx.emit(TerminalPanelEvent::Close);
                    })),
            );

        let output = v_flex()
            .id("terminal-output")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .px_2()
            .py_1()
            .gap_0()
            .font_family(mono.clone())
            .text_sm()
            .text_color(theme.foreground)
            .children(
                self.lines
                    .iter()
                    .enumerate()
                    .map(|(i, line)| {
                        div()
                            .id(("term-line", i))
                            .whitespace_nowrap()
                            .child(selectable_text(("terminal-line-text", i), line))
                    })
                    .collect::<Vec<_>>(),
            );

        let prompt = h_flex()
            .items_center()
            .gap_1()
            .px_2()
            .py_1()
            .border_t_1()
            .border_color(border)
            .child(
                div()
                    .font_family(mono.clone())
                    .text_sm()
                    .text_color(muted)
                    .child(selectable_text("terminal-prompt", ">").text_sm()),
            )
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&self.input)
                        .xsmall()
                        .w_full()
                        .rounded_none()
                        .bordered(false)
                        .focus_bordered(false)
                        .font_family(mono),
                ),
            );

        card(cx)
            .key_context(KEY_CONTEXT)
            .on_action(
                cx.listener(|this, _: &ToggleTerminalFullscreen, window, cx| {
                    this.toggle_fullscreen(window, cx);
                }),
            )
            .child(header)
            .child(output)
            .child(prompt)
    }
}
