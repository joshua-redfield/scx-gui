//! Reading the loader's journal for the Journal page.

use std::process::Command;

/// How many of the newest journal lines are shown.
const LINES: &str = "200";

/// Returns the newest `scx_loader` journal lines, or an explanation of why there are none.
pub async fn read_loader_journal() -> String {
    // `journalctl` blocks, so it runs off the async threads.
    tokio::task::spawn_blocking(run_journalctl)
        .await
        .unwrap_or_else(|e| format!("Could not read the journal: {e}"))
}

/// Runs `journalctl` and turns its result into the text to show.
fn run_journalctl() -> String {
    let output = Command::new("journalctl")
        .args(["-u", "scx_loader", "-n", LINES, "--no-pager", "--no-hostname", "--all"])
        .output();
    let output = match output {
        Ok(output) => output,
        Err(e) => return format!("Could not run journalctl: {e}"),
    };

    let entries = strip_escapes(&String::from_utf8_lossy(&output.stdout));
    let entries = entries.trim_end();
    if !entries.is_empty() && entries != "-- No entries --" {
        return entries.to_string();
    }
    // Usually a permissions hint, which journalctl prints to stderr.
    let reason = String::from_utf8_lossy(&output.stderr);
    format!("No journal entries for scx_loader.\n\n{}", reason.trim()).trim_end().to_string()
}

/// Removes terminal color codes, which schedulers may write into their log lines.
fn strip_escapes(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
        } else if chars.next() == Some('[') {
            // A code ends at its first letter.
            chars.by_ref().find(char::is_ascii_alphabetic);
        }
    }
    out
}