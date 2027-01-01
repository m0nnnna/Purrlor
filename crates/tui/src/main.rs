//! `purrlor-tui`: takes the terminal, and gives it back.
use std::{env, io::{self, Write, stdout}, process::{ExitCode, Stdio}, time::Duration};

use crossterm::{
    clipboard::CopyToClipboard,
    event::{DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste, EnableFocusChange, EnableMouseCapture, EventStream},
    execute,
};
use futures_util::StreamExt;
use purrlor_tui::{app::{App, Do, Flags}, draw::draw, session::{self, Folder}};
use tokio::{io::AsyncWriteExt, process::Command};

const HELP: &str = "Purrlor in a terminal.

  purrlor-tui [server]   the server to sign in to, if it isn't purr.meowops.net

  --compact   one line for each message, as on IRC
  --no-bell   no bell when someone mentions you or writes to you
  --logout    sign out, and leave nothing of yours on this device
  --version";

#[tokio::main]
async fn main() -> ExitCode {
    let mut flags = Flags { compact: false, bell: true, server: "https://purr.meowops.net".into(), downloads: session::downloads() };
    let mut log_out = false;
    for word in env::args().skip(1) {
        match word.as_str() {
            "--compact" => flags.compact = true,
            "--no-bell" => flags.bell = false,
            "--logout" => log_out = true,
            "--version" => {
                println!("purrlor-tui {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            "--help" | "-h" => {
                println!("{HELP}");
                return ExitCode::SUCCESS;
            }
            server if !server.starts_with('-') => flags.server = server.into(),
            other => {
                eprintln!("There is no {other}.\n\n{HELP}");
                return ExitCode::FAILURE;
            }
        }
    }
    match run(flags, log_out).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("purrlor-tui: {why}");
            ExitCode::FAILURE
        }
    }
}

async fn run(flags: Flags, log_out: bool) -> Result<(), String> {
    let folder = Folder::open(&Folder::usual())?;
    if log_out {
        println!("{}", match App::log_out(&folder).await {
            None => "You weren't signed in.",
            Some(true) => "Signed out. Nothing of yours is left here.",
            Some(false) => "Nothing of yours is left here. The server couldn't be told: sign this device out in Purrlor, under your devices.",
        });
        return Ok(());
    }
    let mut app = App::new(folder, flags);
    let mut terminal = ratatui::try_init().map_err(|error| error.to_string())?;
    // Ratatui gives the screen back when the program breaks. This gives back the rest.
    let then = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |what| {
        give_back();
        then(what);
    }));
    let done = match execute!(stdout(), EnableMouseCapture, EnableBracketedPaste, EnableFocusChange) {
        Ok(()) => show(&mut terminal, &mut app).await,
        Err(error) => Err(error),
    };
    give_back();
    ratatui::restore();
    done.map_err(|error| error.to_string())
}

fn give_back() {
    let _ = execute!(stdout(), DisableFocusChange, DisableBracketedPaste, DisableMouseCapture);
}

async fn show(terminal: &mut ratatui::DefaultTerminal, app: &mut App) -> io::Result<()> {
    let mut events = EventStream::new();
    let mut tick = tokio::time::interval(Duration::from_millis(500));
    while !app.over {
        terminal.draw(|frame| draw(frame, app))?;
        tokio::select! {
            event = events.next() => match event {
                Some(event) => app.event(event?),
                // The terminal is gone.
                None => return Ok(()),
            },
            () = app.wait() => {}
            _ = tick.tick() => app.tick(),
        }
        for what in std::mem::take(&mut app.todo) {
            match what {
                Do::Bell => {
                    stdout().write_all(b"\x07")?;
                    stdout().flush()?;
                }
                Do::Copy(text) => copy(text)?,
                Do::Open(what) => {
                    let _ = open::that_detached(what);
                }
            }
        }
    }
    Ok(())
}

/// Through the terminal, which also works from far away, and through Wayland for terminals that don't do that.
fn copy(text: String) -> io::Result<()> {
    execute!(stdout(), CopyToClipboard::to_clipboard_from(&text))?;
    if env::var_os("WAYLAND_DISPLAY").is_some()
        && let Ok(mut program) = Command::new("wl-copy").stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
    {
        tokio::spawn(async move {
            if let Some(mut to) = program.stdin.take() {
                let _ = to.write_all(text.as_bytes()).await;
            }
            let _ = program.wait().await;
        });
    }
    Ok(())
}
