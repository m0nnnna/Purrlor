//! Puts an `App` on the screen.
use std::time::{SystemTime, UNIX_EPOCH};

use purrlor_core::{Status, protocol::Kind};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Position, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Clear, Paragraph},
};

use crate::{app::{App, Asks, QUICK, SignIn, Spot}, lines::{ACCENT, DIM, EDGE, Look, WARN}, typing::Typing, words};

const SIDE: u16 = 26;
/// Less than this has no room for a list and a chat.
const LEAST: (u16, u16) = (50, 12);
/// The box one types in grows to this many lines.
const MOST_TYPED: usize = 6;

pub fn draw(frame: &mut Frame, app: &mut App) {
    app.spots.clear();
    let area = frame.area();
    if area.width < LEAST.0 || area.height < LEAST.1 {
        frame.render_widget(Paragraph::new("This terminal is too small for Purrlor.\n=^.^= make it a little larger").style(DIM), area);
        return;
    }
    if app.status().is_none() {
        return sign_in(frame, area, &app.sign_in);
    }
    let typed = app.typed.lines(usize::from(area.width - SIDE - 4)).0.len().min(MOST_TYPED) as u16;
    let [head, body, foot] = Layout::vertical([Constraint::Length(1), Constraint::Min(5), Constraint::Length(1)]).areas(area);
    let [side, main] = Layout::horizontal([Constraint::Length(SIDE), Constraint::Min(20)]).areas(body);
    let [chat, box_] = Layout::vertical([Constraint::Min(3), Constraint::Length(typed + 2)]).areas(main);
    header(frame, head, app);
    sidebar(frame, side, app);
    messages(frame, chat, app);
    composer(frame, box_, app);
    footer(frame, foot, app);
    asks(frame, area, app);
}

fn boxed(title: Line<'static>) -> Block<'static> {
    Block::bordered().border_type(BorderType::Rounded).border_style(EDGE).title(title)
}

/// A window in the middle, of so many columns and lines.
fn window(frame: &mut Frame, area: Rect, width: u16, height: u16, title: &str) -> Rect {
    let area = area.centered(Constraint::Length(width.min(area.width)), Constraint::Length(height.min(area.height)));
    let block = boxed(Line::styled(format!(" {title} "), ACCENT));
    let inner = block.inner(area);
    frame.render_widget(Clear, area);
    frame.render_widget(block, area);
    inner
}

/// One line to type in, which shows the end of what is too long for it.
fn field(frame: &mut Frame, area: Rect, typing: &Typing, hidden: bool, active: bool) {
    let (lines, (column, line)) = if hidden {
        Typing::with("•".repeat(typing.text().chars().count())).lines(usize::from(area.width))
    } else {
        typing.lines(usize::from(area.width))
    };
    if let Some(text) = lines.get(line) {
        frame.render_widget(Paragraph::new(text.clone()).style(Style::new().add_modifier(Modifier::UNDERLINED)), area);
    }
    if active {
        frame.set_cursor_position(Position::new(area.x + column as u16, area.y));
    }
}

fn sign_in(frame: &mut Frame, area: Rect, form: &SignIn) {
    let inner = window(frame, area, 64, 12, "purrlor");
    let row = |at: u16| Rect { x: inner.x + 2, y: inner.y + at, width: inner.width.saturating_sub(4), height: 1 };
    let put = |frame: &mut Frame, at: u16, line: Line<'static>| frame.render_widget(line, row(at));
    put(frame, 0, Line::from(vec![Span::styled("=^.^= ", ACCENT), Span::styled("a cozy terminal for your Spaces", DIM)]));
    let mut typed = |at: u16, label: &str, typing: &Typing, hidden: bool, active: bool| {
        let row = row(at);
        frame.render_widget(Line::styled(label.to_owned(), if active { ACCENT } else { DIM }), row);
        field(frame, Rect { x: row.x + 11, width: row.width.saturating_sub(11), ..row }, typing, hidden, active && !form.busy);
    };
    if form.second.is_some() {
        typed(2, "Code", &form.code, false, true);
        put(frame, 4, Line::styled("From your authenticator app, or one of your recovery codes.", DIM));
    } else {
        for (at, label) in ["Server", "Name", "Password"].into_iter().enumerate() {
            typed(2 + at as u16, label, &form.fields[at], at == 2, form.at == at);
        }
        put(frame, 5, Line::styled("No account yet? Make one on the server's website.", DIM));
    }
    let said = if form.busy { Line::styled("Signing in…", DIM) } else { Line::styled(form.wrong.clone(), WARN) };
    frame.render_widget(Paragraph::new(said).wrap(ratatui::widgets::Wrap { trim: true }), Rect { height: 2, ..row(7) });
    put(frame, 9, Line::styled(if form.second.is_some() { "Enter signs in · Esc goes back" } else { "Tab next field · Enter signs in · Esc quits" }, DIM));
}

fn header(frame: &mut Frame, area: Rect, app: &App) {
    let host = app.session.as_ref().map_or("", |session| session.origin.split_once("://").map_or("", |(_, host)| host));
    let called = app.groups.iter().any(|group| group.mentions > 0);
    let (face, style) = if called { ("=O.O=", WARN) } else if app.is_idle() { ("=-.-=", DIM) } else { ("=^.^=", ACCENT) };
    let me = app.me.as_ref().map(|me| words::short(&me.name, app.home())).unwrap_or_default();
    frame.render_widget(Line::from(vec![Span::styled(" purrlor", ACCENT), Span::styled(format!(" ─ {host}"), DIM)]), area);
    frame.render_widget(Line::from(vec![Span::styled(face, style), Span::raw(format!(" {me} "))]).right_aligned(), area);
}

fn sidebar(frame: &mut Frame, area: Rect, app: &mut App) {
    // The Spaces get no more than half, and the one on the screen always shows.
    let half = (area.height / 2).max(4);
    let spaces = (app.groups.len() as u16 + 2).min(half);
    let [top, below] = Layout::vertical([Constraint::Length(spaces), Constraint::Min(3)]).areas(area);
    let mut spots = Vec::new();

    let block = boxed(Line::styled(" Spaces ", DIM));
    let inner = block.inner(top);
    frame.render_widget(block, top);
    let at = app.groups.iter().position(|group| group.space == app.group).unwrap_or(0);
    for (line, (number, group)) in app.groups.iter().enumerate().skip(first(at, app.groups.len(), inner.height)).take(inner.height.into()).enumerate() {
        let row = Rect { y: inner.y + line as u16, height: 1, ..inner };
        let on = group.space == app.group;
        let key = if number < 9 { format!("{} ", number + 1) } else { "  ".into() };
        list_row(frame, row, vec![Span::styled(key, DIM)], &group.name, on, group.unread, group.mentions);
        spots.push((row, Spot::Group(group.space)));
    }

    let name = app.groups.get(at).map(|group| group.name.clone()).unwrap_or_default();
    let block = boxed(Line::styled(format!(" {} ", words::cut(&name, usize::from(SIDE) - 6)), DIM));
    let inner = block.inner(below);
    frame.render_widget(block, below);
    // Who is in a call is listed below its channel.
    enum Part<'a> {
        Row(&'a crate::app::Row),
        Face(&'a str),
    }
    let parts: Vec<Part> = app.rows.iter().flat_map(|row| std::iter::once(Part::Row(row)).chain(row.faces.iter().map(|face| Part::Face(face)))).collect();
    let at = parts.iter().position(|part| matches!(part, Part::Row(row) if Some((row.space, row.channel)) == app.open)).unwrap_or(0);
    for (line, part) in parts.iter().skip(first(at, parts.len(), inner.height)).take(inner.height.into()).enumerate() {
        let area = Rect { y: inner.y + line as u16, height: 1, ..inner };
        match part {
            Part::Face(name) => frame.render_widget(Line::styled(words::cut(&format!("    ◦ {name}"), area.width.into()), DIM), area),
            Part::Row(row) if row.kind == Kind::Category => frame.render_widget(Line::styled(words::cut(&row.name.to_uppercase(), area.width.into()), DIM), area),
            Part::Row(row) => {
                list_row(frame, area, vec![Span::styled(row.mark(), DIM)], &row.name, Some((row.space, row.channel)) == app.open, row.unread, row.mentions);
                spots.push((area, Spot::Row(row.space, row.channel)));
            }
        }
    }
    if app.rows.is_empty() {
        let hint = if app.group.is_none() { "Nobody here yet.\n/dm name writes to someone." } else { "No channels." };
        frame.render_widget(Paragraph::new(hint).style(DIM).wrap(ratatui::widgets::Wrap { trim: true }), inner);
    }
    app.spots.append(&mut spots);
}

/// The first of a list to show so that number `at` is among them.
fn first(at: usize, all: usize, height: u16) -> usize {
    let height = usize::from(height);
    (at + 1).saturating_sub(height).max(at.saturating_sub(height / 2)).min(all.saturating_sub(height))
}

fn list_row(frame: &mut Frame, area: Rect, mut lead: Vec<Span<'static>>, name: &str, on: bool, unread: bool, mentions: i64) {
    let end = if mentions > 0 { format!(" {} ", if mentions > 99 { "99+".into() } else { mentions.to_string() }) } else if unread { " • ".into() } else { String::new() };
    let taken = Line::from(lead.clone()).width() + Span::raw(&end).width();
    let style = if on { ACCENT } else if unread { Style::new().add_modifier(Modifier::BOLD) } else { DIM };
    lead.push(Span::styled(words::cut(name, usize::from(area.width).saturating_sub(taken)), style));
    frame.render_widget(Line::from(lead), area);
    let width = (Span::raw(&end).width() as u16).min(area.width);
    frame.render_widget(Line::styled(end, if mentions > 0 { WARN } else { ACCENT }), Rect { x: area.right() - width, width, ..area });
}

fn messages(frame: &mut Frame, area: Rect, app: &mut App) {
    let here = &app.here;
    let mut title = vec![Span::raw(" ")];
    if let Some((_, channel)) = app.open {
        let mark = app.rows.iter().find(|row| row.channel == channel).map_or("", |row| row.mark());
        title.push(Span::styled(format!("{mark}{}", here.name), ACCENT));
        if here.dm.is_some() {
            title.push(Span::styled(" 🔒", DIM));
        } else if !here.members.is_empty() {
            title.push(Span::styled(format!(" {} members, {} here", here.members.len(), app.there()), DIM));
        }
        if !here.topic.is_empty() {
            title.push(Span::styled(format!(" ─ {}", here.topic), DIM));
        }
    }
    let room = usize::from(area.width).saturating_sub(4);
    let mut taken = 0;
    for span in &mut title {
        let cut = words::cut(&span.content, room.saturating_sub(taken));
        taken += Span::raw(&cut).width();
        span.content = cut.into();
    }
    title.push(Span::raw(" "));
    let mut block = boxed(Line::from(title));
    let inner = block.inner(area);
    app.page = inner.height.into();

    if app.open.is_none() {
        frame.render_widget(block, area);
        let hint = if app.status() != Some(Status::Online) { "" } else if app.groups.len() > 1 { "Pick a channel: Tab, or Ctrl+K." } else { "You are in no Space yet. /join and an invite link gets you into one." };
        return frame.render_widget(Paragraph::new(hint).style(DIM).centered(), inner);
    }
    if here.nsfw {
        frame.render_widget(block, area);
        let text = format!("{} is marked NSFW.\nIt may have adult content that isn't safe to have on a screen around other people.\n\nEnter: I'm 18 or older, continue", here.name);
        return frame.render_widget(Paragraph::new(text).centered().wrap(ratatui::widgets::Wrap { trim: true }), inner);
    }

    // Each message's lines, and whose they are.
    let called = |name: &str| app.called(name);
    let about = |id| app.about(id);
    let me = app.me.as_ref().map(|me| me.name.clone()).unwrap_or_default();
    let roles = here.place.as_ref().map(|place| place.me.roles.clone()).unwrap_or_default();
    let look = Look {
        width: inner.width.into(), compact: app.compact, me: &me, roles: &roles, called: &called,
        blocked: &app.blocked, covered: &app.covered, picked: app.picked, about: &about,
    };
    let mut all: Vec<(Line<'static>, Option<purrlor_core::protocol::Id>)> = Vec::new();
    if here.start {
        all.push((Line::styled(format!(" This is where {} begins.", here.name), DIM), None));
    }
    let mut lined = false;
    let mut before = None;
    // How many lines are new since the last time, so that someone who reads further up stays where they are.
    let mut new = None;
    for shown in &here.messages {
        let message = &shown.message;
        if let Some(line) = app.line && !lined && message.n > line && message.by != me {
            lined = true;
            all.push((Line::styled("── new ──", WARN), None));
        }
        all.extend(look.message(shown, before).into_iter().map(|line| (line, Some(message.id))));
        if Some(message.id) == app.last {
            new = Some(all.len());
        }
        before = Some(shown);
    }
    let last = here.messages.last().map(|shown| shown.message.id);
    let grown = new.map_or(0, |at| all.len() - at);

    let height = usize::from(inner.height);
    let most = all.len().saturating_sub(height);
    let mut scroll = if app.scroll > 0 { (app.scroll + grown).min(most) } else { 0 };
    // What is picked shows.
    if let Some(picked) = app.picked {
        let of = |(_, id): &(Line, Option<_>)| *id == Some(picked);
        if let (Some(top), Some(bottom)) = (all.iter().position(of), all.iter().rposition(of)) {
            let end = all.len() - scroll;
            if top < end.saturating_sub(height) {
                scroll = all.len().saturating_sub(top + height);
            } else if bottom >= end {
                scroll = all.len() - bottom - 1;
            }
        }
    }
    if scroll > 0 {
        block = block.title_bottom(Line::styled(format!(" ↓ {scroll} more "), ACCENT).right_aligned());
    }
    let writers = app.writers();
    let typing = match &writers[..] {
        [] => None,
        [one] => Some(format!(" {one} is typing… ")),
        [one, two] => Some(format!(" {one} and {two} are typing… ")),
        _ => Some(" Several people are typing… ".into()),
    };
    if let Some(typing) = typing {
        block = block.title_bottom(Line::styled(words::cut(&typing, usize::from(area.width) / 2), DIM));
    }
    frame.render_widget(block, area);
    let end = all.len() - scroll;
    let from = end.saturating_sub(height);
    // A short talk stands at the bottom, where one types.
    let top = inner.y + (height - (end - from)) as u16;
    let mut spots = Vec::new();
    for (at, (line, id)) in all.into_iter().skip(from).take(end - from).enumerate() {
        let row = Rect { y: top + at as u16, height: 1, ..inner };
        frame.render_widget(line, row);
        if let Some(id) = id {
            spots.push((row, Spot::Message(id)));
        }
    }
    (app.scroll, app.most_scroll, app.last) = (scroll, most, last);
    app.spots.append(&mut spots);
}

fn composer(frame: &mut Frame, area: Rect, app: &App) {
    let about = |id| app.about(id).map(|message| app.called(&message.by)).unwrap_or_default();
    let title = if app.editing.is_some() {
        Line::styled(" ✎ editing, Esc stops ", ACCENT)
    } else if let Some(reply) = app.replying {
        Line::styled(format!(" ↳ {}, Esc stops ", words::cut(&about(reply), 30)), ACCENT)
    } else {
        Line::default()
    };
    let block = boxed(title);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let locked = app.here.dm.is_some() && app.is_locked();
    if app.typed.is_empty() {
        let hint = match () {
            () if app.open.is_none() => "/help".into(),
            () if locked => match app.code() {
                Some(code) => format!("Waiting for another device of yours. Its code for this one: {code}"),
                None => "Locked. /unlock opens your DMs with your recovery key, /unlock ask with another device.".into(),
            },
            () if app.here.nsfw => String::new(),
            () if !app.here.may_send => "You can only read here.".into(),
            () => format!("Write to {}…", app.here.name),
        };
        frame.render_widget(Line::styled(words::cut(&hint, inner.width.into()), DIM), inner);
        if app.asks.is_none() {
            frame.set_cursor_position(inner.as_position());
        }
        return;
    }
    let (lines, (column, line)) = app.typed.lines(inner.width.into());
    let from = (line + 1).saturating_sub(inner.height.into());
    let text: Vec<Line> = lines.into_iter().skip(from).take(inner.height.into()).map(Line::raw).collect();
    frame.render_widget(Paragraph::new(text), inner);
    if app.asks.is_none() {
        frame.set_cursor_position(Position::new(inner.x + column as u16, inner.y + (line - from) as u16));
    }
}

fn footer(frame: &mut Frame, area: Rect, app: &App) {
    let width = usize::from(area.width) - 1;
    let line = match app.status() {
        Some(Status::Stopped(code)) => Line::styled(format!(" {}", words::why(code)), WARN),
        _ if app.said().is_some() => Line::raw(format!(" {}", app.said().unwrap_or_default())),
        // A cat walks by until the connection is there.
        Some(Status::Connecting) => {
            let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |now| now.as_millis() / 250) as usize;
            Line::styled(format!(" connecting {}ᓚᘏᗢ", " ".repeat(now % width.saturating_sub(20).max(1))), DIM)
        }
        Some(Status::Offline) => Line::styled(" Offline. What you write is sent when the server is back.", WARN),
        _ => match app.picked.and_then(|id| app.about(id)) {
            Some(message) if app.here.messages.iter().any(|shown| shown.message.id == message.id && shown.failed.is_some()) => Line::styled(" s send again · d drop it · Esc", DIM),
            Some(message) => {
                let mut hints = vec!["r reply", "e react"];
                if app.is_mine(&message) {
                    hints.extend(["i edit", "d d delete"]);
                }
                hints.push("y copy");
                if !message.files.is_empty() || !purrlor_core::text::links(&message.text).is_empty() {
                    hints.push("o open");
                }
                hints.push("Esc");
                Line::styled(format!(" {}", hints.join(" · ")), DIM)
            }
            None => Line::styled(" ↑ pick a message · Tab next channel · Ctrl+K jump · Alt+1-9 Spaces · /help · Ctrl+C quit", DIM),
        },
    };
    let text = words::cut(&line.to_string(), width);
    frame.render_widget(Line::styled(text, line.style), area);
}

fn asks(frame: &mut Frame, area: Rect, app: &App) {
    match &app.asks {
        None => {}
        Some(Asks::Jump { typed, at }) => {
            let all = app.jumps(typed.text());
            let inner = window(frame, area, 54, 14, "Jump to");
            field(frame, Rect { height: 1, ..inner }, typed, false, true);
            let list = Rect { y: inner.y + 1, height: inner.height.saturating_sub(1), ..inner };
            let at = (*at).min(all.len().saturating_sub(1));
            for (line, (number, (.., name))) in all.iter().enumerate().skip(first(at, all.len(), list.height)).take(list.height.into()).enumerate() {
                let on = number == at;
                let text = words::cut(&format!("{} {name}", if on { "›" } else { " " }), list.width.into());
                frame.render_widget(Line::styled(text, if on { ACCENT } else { DIM }), Rect { y: list.y + line as u16, height: 1, ..list });
            }
        }
        Some(Asks::React { typed, .. }) => {
            let inner = window(frame, area, 54, 5, "React");
            let quick: Vec<String> = QUICK.iter().enumerate().map(|(at, what)| format!("{} {what}", at + 1)).collect();
            frame.render_widget(Line::raw(quick.join("   ")), Rect { height: 1, ..inner });
            frame.render_widget(Line::styled("or type any emoji, or :name:, and Enter", DIM), Rect { y: inner.y + 1, height: 1, ..inner });
            field(frame, Rect { y: inner.y + 2, height: 1, ..inner }, typed, false, true);
        }
        Some(Asks::Words(typed)) => {
            let inner = window(frame, area, 70, 7, "Your recovery key");
            frame.render_widget(Paragraph::new("The twelve words you wrote down when you made it, with spaces between them.").style(DIM), Rect { height: 1, ..inner });
            let (lines, (column, line)) = typed.lines(inner.width.into());
            let from = (line + 1).saturating_sub(3);
            frame.render_widget(Paragraph::new(lines.into_iter().skip(from).take(3).map(Line::raw).collect::<Vec<_>>()), Rect { y: inner.y + 1, height: 3, ..inner });
            frame.set_cursor_position(Position::new(inner.x + column as u16, inner.y + 1 + (line - from) as u16));
            frame.render_widget(Line::styled("Enter opens your messages · Esc", DIM), Rect { y: inner.y + 4, height: 1, ..inner });
        }
    }
}
