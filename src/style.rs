//! Lightweight ANSI terminal styling for `mio` CLI output and `clap` help text.
//!
//! Respects `NO_COLOR` and `CLICOLOR_FORCE` automatically; `--json` output never uses ANSI codes.

use clap::builder::styling::{AnsiColor, Effects, Styles};
use std::io::IsTerminal as _;

/// Return styled `clap` help palette (bold cyan headers, bold green subcommands, yellow placeholders).
pub fn clap_styles() -> Styles {
    Styles::styled()
        .header(AnsiColor::Cyan.on_default() | Effects::BOLD)
        .usage(AnsiColor::Cyan.on_default() | Effects::BOLD)
        .literal(AnsiColor::Green.on_default() | Effects::BOLD)
        .placeholder(AnsiColor::Yellow.on_default())
        .valid(AnsiColor::Green.on_default())
        .invalid(AnsiColor::Red.on_default() | Effects::BOLD)
        .error(AnsiColor::Red.on_default() | Effects::BOLD)
}

/// Whether ANSI color output should be emitted to stdout.
pub fn colors_enabled() -> bool {
    if std::env::var_os("NO_COLOR").is_some() {
        return false;
    }
    if std::env::var_os("CLICOLOR_FORCE").is_some_and(|v| v != "0" && !v.is_empty()) {
        return true;
    }
    std::io::stdout().is_terminal()
}

/// Wrap `text` in an ANSI escape code when `enabled` is true.
pub fn paint(code: &str, text: &str, enabled: bool) -> String {
    if enabled {
        format!("\x1b[{code}m{text}\x1b[0m")
    } else {
        text.to_string()
    }
}

pub fn bold_cyan(text: &str) -> String {
    paint("1;36", text, colors_enabled())
}

pub fn bold_green(text: &str) -> String {
    paint("1;32", text, colors_enabled())
}

pub fn bold_red(text: &str) -> String {
    paint("1;31", text, colors_enabled())
}

pub fn bold_yellow(text: &str) -> String {
    paint("1;33", text, colors_enabled())
}

pub fn dim(text: &str) -> String {
    paint("2", text, colors_enabled())
}

pub fn badge_pass() -> String {
    paint("1;30;42", " PASS ", colors_enabled())
}

pub fn badge_fail() -> String {
    paint("1;37;41", " FAIL ", colors_enabled())
}

pub fn badge_error() -> String {
    paint("1;31", "ERROR", colors_enabled())
}

pub fn badge_warn() -> String {
    paint("1;33", "WARN ", colors_enabled())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paint_wraps_ansi_only_when_enabled() {
        assert_eq!(paint("1;32", "ok", false), "ok");
        assert_eq!(paint("1;32", "ok", true), "\x1b[1;32mok\x1b[0m");
    }
}
