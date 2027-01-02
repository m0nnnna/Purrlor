//! What things are called, and how times look.
use purrlor_core::protocol::{Audit, Code, Failure, Permission};

use std::sync::{PoisonError, RwLock};

use crate::host;

pub fn why(code: Code) -> &'static str {
    match code {
        Code::BadRequest => "That can't be done like this. Check what you entered.",
        Code::SignedOut => "You are signed out.",
        Code::StepUp => "Confirm it's you first.",
        Code::NeedsSecond => "This server asks for a second sign-in step.",
        Code::Forbidden => "You aren't allowed to do that.",
        Code::NotFound => "That isn't there any more.",
        Code::BlockedWord => "There is a word in it that isn't allowed here.",
        Code::Conflict => "That doesn't fit with how things are now.",
        Code::TooLarge => "That is too long or too much.",
        Code::SlowDown => "Too many tries. Wait a moment.",
        Code::HomeOffline => "The server for this can't be reached. Check your connection, or try again later.",
        Code::TooOld => "Purrlor was updated. Reload to go on.",
        Code::ServerError | Code::Unknown => "Something went wrong on the server.",
    }
}

/// Why something was refused, naming the word if it was for one.
pub fn refused(code: Code, word: Option<&str>) -> String {
    match (code, word) {
        (Code::BlockedWord, Some(word)) => format!("\u{201c}{word}\u{201d} isn't allowed here."),
        _ => why(code).into(),
    }
}

pub fn failure(failure: &Failure) -> String {
    match (failure.code, failure.wait, &failure.reference) {
        (Code::SlowDown, Some(wait), _) => format!("Too many tries. Try again in {}.", length(wait as i64)),
        (code, _, Some(reference)) => format!("{} Reference: {reference}", why(code)),
        (code, ..) => why(code).into(),
    }
}

/// Someone's name without the server, for when that is clear.
///
/// Someone of another server keeps theirs, or they could pass for the one here who is called the same.
pub fn short(name: &str) -> &str {
    let name = name.strip_prefix('@').unwrap_or(name);
    let home = HOME.read().unwrap_or_else(PoisonError::into_inner);
    match name.split_once(':') {
        Some((own, server)) if home.is_empty() || *home == server => own,
        _ => name,
    }
}

/// The server the app is signed in to.
static HOME: RwLock<String> = RwLock::new(String::new());

/// Says whose names go without their server: those of the server in this one.
pub fn at_home(name: &str) {
    if let Some((_, server)) = name.split_once(':') {
        *HOME.write().unwrap_or_else(PoisonError::into_inner) = server.to_owned();
    }
}

/// Always the same colour for the same name.
pub fn hue(name: &str) -> u32 {
    name.bytes().fold(7_u32, |hash, byte| hash.wrapping_mul(31).wrapping_add(byte.into())) % 360
}

pub fn initials(name: &str) -> String {
    let name = name.strip_prefix('@').map_or(name, |name| name.split(':').next().unwrap_or(name));
    let words: Vec<&str> = name.split([' ', '-', '_', '.']).filter(|word| !word.is_empty()).collect();
    match words[..] {
        [] => "?".into(),
        [one] => one.chars().take(2).collect(),
        [first, second, ..] => first.chars().take(1).chain(second.chars().take(1)).collect(),
    }
}

const DAY: i64 = 24 * 60 * 60 * 1000;
pub const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
const DAYS: [&str; 7] = ["Thursday", "Friday", "Saturday", "Sunday", "Monday", "Tuesday", "Wednesday"];

/// Which day it is here at a moment, counted from 1970.
pub fn day(at: i64) -> i64 {
    (at + host::offset(at)).div_euclid(DAY)
}

/// `14:05`
pub fn clock(at: i64) -> String {
    let minutes = (at + host::offset(at)).rem_euclid(DAY) / 60_000;
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

/// `14:05:09` and `2026.10.10 Sat`
pub fn clock_face(at: i64) -> (String, String) {
    let (year, month, of_month) = date(day(at));
    let second = (at + host::offset(at)).rem_euclid(60_000) / 1000;
    (format!("{}:{second:02}", clock(at)), format!("{year}.{:02}.{of_month:02} {}", month + 1, &DAYS[day(at).rem_euclid(7) as usize][..3]))
}

/// Year, month from 0 and day of the month. After Howard Hinnant's `civil_from_days`.
pub fn date(day: i64) -> (i64, usize, i64) {
    let day = day + 719_468;
    let era = day.div_euclid(146_097);
    let of_era = day.rem_euclid(146_097);
    let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let month = (5 * of_year + 2) / 153;
    let month_from_0 = (month + 2) % 12;
    (year + era * 400 + i64::from(month >= 10), month_from_0 as usize, of_year - (153 * month + 2) / 5 + 1)
}

/// The day, counted from 1970, of a date as `date` gives it.
pub fn civil(year: i64, month: usize, day: i64) -> i64 {
    let month = month as i64 + 1;
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let of_era = year.rem_euclid(400);
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
}

/// The moment it is when clocks here show this, both counted as if here were UTC.
pub fn from_here(shown: i64) -> i64 {
    // Near a change of the clocks the first guess can be an hour off.
    let guess = shown - host::offset(shown);
    shown - host::offset(guess)
}

/// A moment as a field for a date and time has it: `2026-12-31T20:00`.
pub fn local(at: i64) -> String {
    let (year, month, of_month) = date(day(at));
    format!("{year:04}-{:02}-{of_month:02}T{}", month + 1, clock(at))
}

pub fn from_local(text: &str) -> Option<i64> {
    let (date, time) = text.split_once('T')?;
    let mut date = date.split('-').map(str::parse::<i64>);
    let (year, month, day) = (date.next()?.ok()?, date.next()?.ok()?, date.next()?.ok()?);
    let mut time = time.split(':').map(|part| part.parse::<i64>().ok());
    let (hours, minutes) = (time.next()??, time.next()??);
    let fine = (1970..10_000).contains(&year) && (1..=12).contains(&month) && (1..=31).contains(&day) && (0..24).contains(&hours) && (0..60).contains(&minutes);
    fine.then(|| from_here(civil(year, month as usize - 1, day) * DAY + (hours * 60 + minutes) * 60_000))
}

/// Which day of the week it is, from 0 for Monday.
pub fn weekday(day: i64) -> i64 {
    (day + 3).rem_euclid(7)
}

pub fn weekday_name(weekday: i64) -> &'static str {
    DAYS[(weekday + 4).rem_euclid(7) as usize]
}

/// The day a week begins on where a language is spoken, such as `en-US`, from 0 for Monday.
pub fn week_begins(language: &str) -> i64 {
    let mut parts = language.split(['-', '_', '.']);
    let (spoken, region) = (parts.next().unwrap_or_default(), parts.find(|part| part.len() == 2).unwrap_or_default().to_uppercase());
    match region.as_str() {
        "US" | "CA" | "MX" | "BR" | "JP" | "KR" | "TW" | "HK" | "IN" | "IL" | "ZA" | "PH" | "TH" | "CO" | "PE" | "VE" | "SA" | "AU" => 6,
        "AE" | "EG" | "DZ" | "BH" | "IQ" | "JO" | "KW" | "LY" | "OM" | "QA" | "SY" | "IR" | "AF" => 5,
        "" if matches!(spoken, "en" | "ja" | "ko" | "he" | "hi" | "pt") => 6,
        "" if matches!(spoken, "ar" | "fa") => 5,
        _ => 0,
    }
}

/// `Today`, `Yesterday` or `Monday 29 December 2026`.
pub fn day_name(day: i64, today: i64) -> String {
    match today - day {
        0 => "Today".into(),
        -1 => "Tomorrow".into(),
        1 => "Yesterday".into(),
        _ => {
            let (year, month, of_month) = date(day);
            format!("{} {of_month} {} {year}", DAYS[day.rem_euclid(7) as usize], MONTHS[month])
        }
    }
}

/// `Saturday 10 October 2026 at 14:05`
pub fn whole(at: i64) -> String {
    format!("{} at {}", day_name(day(at), i64::MIN / 2), clock(at))
}

/// `Today at 14:05`
pub fn moment(at: i64, now: i64) -> String {
    format!("{} at {}", day_name(day(at), day(now)), clock(at))
}

/// Roughly how long something is.
pub fn length(ms: i64) -> String {
    let many = |count: i64, what: &str| format!("{count} {what}{}", if count == 1 { "" } else { "s" });
    match ms {
        ..=59_999 => many((ms + 999) / 1000, "second"),
        60_000..3_600_000 => many((ms + 59_999) / 60_000, "minute"),
        3_600_000..DAY => many((ms + 1_800_000) / 3_600_000, "hour"),
        _ => many((ms + DAY / 2) / DAY, "day"),
    }
}

/// How long ago something was.
pub fn ago(at: i64, now: i64) -> String {
    if now - at < 60_000 { "just now".into() } else { format!("{} ago", length(now - at)) }
}

/// A permission, what it lets someone do, and the heading it is under.
pub fn permission(permission: Permission) -> (&'static str, &'static str) {
    match permission {
        Permission::ChannelSee => ("See channels", ""),
        Permission::MessageSend => ("Send messages", ""),
        Permission::MessageReact => ("React to messages", ""),
        Permission::MessageFiles => ("Send files", ""),
        Permission::VoiceJoin => ("Join voice channels", ""),
        Permission::VoiceSpeak => ("Speak", ""),
        Permission::VoiceVideo => ("Use a camera", ""),
        Permission::VoiceScreen => ("Share a screen", ""),
        Permission::InviteCreate => ("Invite people", ""),
        Permission::PostCreate => ("Post in the Space", ""),
        Permission::MessageDelete => ("Delete others' messages", ""),
        Permission::MessagePin => ("Pin messages", ""),
        Permission::SlowmodeExempt => ("Ignore slowmode", ""),
        Permission::MentionEveryone => ("Mention everyone and roles", ""),
        Permission::MemberTimeout => ("Time members out", "They can only read until it ends."),
        Permission::MemberKick => ("Kick members", "They can come back with an invite."),
        Permission::MemberBan => ("Ban members", "They can't come back."),
        Permission::VoiceMute => ("Mute others in voice", ""),
        Permission::VoiceMove => ("Move others between voice channels", ""),
        Permission::ReportReview => ("Review reports", ""),
        Permission::NewsEdit => ("Edit the news", ""),
        Permission::EventManage => ("Manage events", "Add to the calendar, change and cancel."),
        Permission::ChannelManage => ("Manage channels", "Make, change, move and delete them."),
        Permission::RoleManage => ("Manage roles", "Only roles below their own."),
        Permission::SpaceManage => ("Change the Space", "Its name, description and who can join."),
        Permission::EmoteManage => ("Manage emotes", ""),
        Permission::AuditRead => ("Read the audit log", ""),
        Permission::Admin => ("Administrator", "Everything above, in every channel. Give it to few people."),
    }
}

pub const GROUPS: [(&str, &[Permission]); 3] = [
    ("Everyone", Permission::EVERYONE),
    ("Moderating", &[
        Permission::MessageDelete, Permission::MessagePin, Permission::SlowmodeExempt, Permission::MentionEveryone, Permission::MemberTimeout, Permission::MemberKick, Permission::MemberBan,
        Permission::VoiceMute, Permission::VoiceMove, Permission::ReportReview, Permission::NewsEdit, Permission::EventManage,
    ]),
    ("Running the Space", &[Permission::ChannelManage, Permission::RoleManage, Permission::SpaceManage, Permission::EmoteManage, Permission::AuditRead, Permission::Admin]),
];

pub fn audit(line: &Audit) -> String {
    let done = match line.action.as_str() {
        "space.change" => "changed the Space",
        "space.news" => "wrote the news",
        "space.give" => "made the owner",
        "channel.create" => "made the channel",
        "channel.change" => "changed the channel",
        "channel.move" => "moved the channel",
        "channel.role" => "changed who may do what in",
        "channel.delete" => "deleted the channel",
        "role.create" => "made the role",
        "role.change" => "changed the role",
        "role.order" => "changed the order of the roles",
        "role.delete" => "deleted the role",
        "member.role" => "changed the roles of",
        "member.timeout" if line.detail.starts_with("0 minutes") => return format!("ended the timeout of {}", short(&line.about)),
        "member.timeout" => "timed out",
        "member.kick" => "kicked",
        "member.ban" => "banned",
        "member.unban" => "lifted the ban of",
        "message.delete" => "deleted a message of",
        "message.nsfw" => "marked as NSFW a message of",
        "message.nsfw_off" => "took the NSFW mark off a message of",
        "post.nsfw" => "marked as NSFW a post of",
        "post.nsfw_off" => "took the NSFW mark off a post of",
        "comment.nsfw" => "marked as NSFW a comment of",
        "comment.nsfw_off" => "took the NSFW mark off a comment of",
        "post.hide" => "hid a post of",
        "post.show" => "showed again a post of",
        "message.pin" => "pinned a message of",
        "message.unpin" => "unpinned a message of",
        "member.nick" => "changed the nickname of",
        "space.words" => return format!("changed the words that can't be said: {}", line.detail),
        "report.close" => return format!("closed a report about {}", short(&line.about)),
        "invite.delete" => "withdrew an invite of",
        "webhook.create" => "made the webhook",
        "webhook.change" => "changed the webhook",
        "event.create" => "planned",
        "event.change" => "changed the event",
        "event.delete" => "cancelled the event",
        "webhook.delete" => "deleted the webhook",
        "emote.add" => "added the emote",
        "emote.rename" => "renamed the emote",
        "emote.delete" => "deleted the emote",
        other => other,
    };
    let about = if line.about.starts_with('@') { short(&line.about) } else { &line.about };
    let detail = if line.detail.is_empty() { String::new() } else { format!(": {}", line.detail) };
    format!("{done} {about}{detail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(date(0), (1970, 0, 1));
        assert_eq!(date(20_816), (2026, 11, 29));
        assert_eq!(date(11_016), (2000, 1, 29));
        assert_eq!(day_name(20_816, 20_820), "Tuesday 29 December 2026");
        assert_eq!((day_name(5, 5), day_name(4, 5), day_name(6, 5)), ("Today".into(), "Yesterday".into(), "Tomorrow".into()));
        assert!((-1000..40_000).all(|day| { let (year, month, of_month) = date(day); civil(year, month, of_month) == day }));
        assert_eq!((weekday(20_816), weekday_name(1)), (1, "Tuesday"));
        let at = 1_798_753_500_000;
        assert_eq!(from_local(&local(at)), Some(at));
        assert_eq!([from_local(""), from_local("2026-13-01T10:00"), from_local("2026-12-01")], [None; 3]);
        assert_eq!(["en-US", "de-DE", "ar-EG", "pt", "fr", "en_GB.UTF-8"].map(week_begins), [6, 0, 5, 6, 0, 0]);
    }

    #[test]
    fn lengths() {
        assert_eq!([500, 61_000, 5 * 3_600_000, 28 * DAY].map(length), ["1 second", "2 minutes", "5 hours", "28 days"]);
        at_home("@tofu:purr.example");
        assert_eq!((short("@luna:meow.example"), initials("@luna:meow.example")), ("luna:meow.example", "lu".into()));
        assert_eq!((short("@mochi:purr.example"), initials("The Cat Club"), initials("@mochi:x")), ("mochi", "TC".into(), "mo".into()));
    }
}
