//! What needs other programs: the clipboard and editors.

use anyhow::{Context, Result, bail};
use std::ffi::OsString;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

/// What the views ask for, as they only draw themselves.
#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    Copy(String),
    Edit { file: String, line: Option<u32> },
}

/// Give `text` to a program that puts it in the clipboard.
fn copy_with(command: &[&str], text: &str) -> Result<()> {
    let mut child = Command::new(command[0])
        .args(&command[1..])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    child.stdin.take().context("it has no input")?.write_all(text.as_bytes())?;
    if !child.wait()?.success() {
        bail!("{} failed", command[0]);
    }
    Ok(())
}

/// Put `text` in the clipboard, and say what was done.
pub fn copy(text: &str) -> Result<String> {
    let has = |name| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    let mut programs: Vec<&[&str]> = Vec::new();
    if cfg!(target_os = "macos") {
        programs.push(&["pbcopy"]);
    }
    if has("WAYLAND_DISPLAY") {
        programs.push(&["wl-copy"]);
    }
    if has("DISPLAY") {
        programs.push(&["xclip", "-selection", "clipboard"]);
        programs.push(&["xsel", "--clipboard", "--input"]);
    }
    if programs.iter().any(|program| copy_with(program, text).is_ok()) {
        return Ok(format!("Copied {text}"));
    }
    // Ask the terminal, which also works from another machine. It doesn't
    // answer, and some ignore this.
    let mut out = std::io::stdout();
    write!(out, "\x1b]52;c;{}\x07", base64(text.as_bytes()))?;
    out.flush()?;
    Ok(format!("Asked the terminal to copy {text}"))
}

fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::new();
    for chunk in bytes.chunks(3) {
        let byte = |i: usize| u32::from(chunk.get(i).copied().unwrap_or(0));
        let bits = byte(0) << 16 | byte(1) << 8 | byte(2);
        for i in 0..4 {
            let digit = DIGITS[(bits >> (18 - 6 * i) & 63) as usize];
            text.push(if i <= chunk.len() { digit as char } else { '=' });
        }
    }
    text
}

/// The arguments that make `editor` go to `line` of `file`.
fn editor_arguments(editor: &str, file: &Path, line: Option<u32>) -> Vec<OsString> {
    let name = Path::new(editor).file_stem().unwrap_or_default().to_string_lossy();
    let Some(line) = line else { return vec![file.into()] };
    let mut place = file.as_os_str().to_owned();
    place.push(format!(":{line}"));
    match &*name {
        "code" | "codium" | "cursor" => vec!["--goto".into(), place],
        "hx" | "helix" | "subl" | "zed" => vec![place],
        _ => vec![format!("+{line}").into(), file.into()],
    }
}

/// Open `file` in the user's editor, and wait until it ends.
pub fn edit(file: &str, line: Option<u32>) -> Result<()> {
    let set = |name| std::env::var(name).ok().filter(|value| !value.trim().is_empty());
    let command = set("VISUAL").or_else(|| set("EDITOR")).unwrap_or_else(|| "vi".into());
    let mut words = command.split_whitespace();
    let editor = words.next().context("there is no editor")?;
    // Absolute, so that it can't be taken for an option.
    let file = std::path::absolute(file)?;
    let status = Command::new(editor)
        .args(words)
        .args(editor_arguments(editor, &file, line))
        .status()
        .with_context(|| format!("can't run {editor}: set EDITOR to your editor"))?;
    if !status.success() {
        bail!("{editor} failed");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_pads() {
        let texts = ["", "f", "fo", "foo", "foobar", "\u{ff}?>"];
        assert_eq!(
            texts.map(|t| base64(t.as_bytes())),
            ["", "Zg==", "Zm8=", "Zm9v", "Zm9vYmFy", "w78/Pg=="]
        );
    }

    #[test]
    fn editors_go_to_lines() {
        let arguments = |editor, line| editor_arguments(editor, Path::new("/x.c"), line);
        assert_eq!(arguments("emacsclient", Some(3)), ["+3", "/x.c"]);
        assert_eq!(arguments("/usr/bin/code", Some(3)), ["--goto", "/x.c:3"]);
        assert_eq!(arguments("vi", None), ["/x.c"]);
    }
}
