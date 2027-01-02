//! One copy of the app for each folder of data. The one that runs holds a lock on a file and listens on this
//! computer alone; a second one tells it what was asked for and ends. The port and a word only this person's
//! programs can read are beside the lock.
use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    path::Path,
    thread,
    time::Duration,
};

/// What one copy asks of the other.
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    Show,
    /// Show this: an address on the server, or a path of the app.
    Open(String),
    Quit,
}

impl Message {
    fn write(&self) -> String {
        match self {
            Self::Show => "show".into(),
            Self::Open(link) => format!("open {}", link.replace(['\n', '\r'], "")),
            Self::Quit => "quit".into(),
        }
    }

    fn read(line: &str) -> Option<Self> {
        match line.split_once(' ').unwrap_or((line, "")) {
            ("show", "") => Some(Self::Show),
            ("quit", "") => Some(Self::Quit),
            ("open", link) if !link.is_empty() => Some(Self::Open(link.into())),
            _ => None,
        }
    }
}

/// Held for as long as this copy runs.
pub struct Only {
    _lock: File,
}

/// Becomes the only one, and `heard` gets what later ones ask for. `None` if there is one already.
pub fn claim(folder: &Path, heard: impl Fn(Message) + Send + 'static) -> io::Result<Option<Only>> {
    let lock = OpenOptions::new().create(true).truncate(false).write(true).open(folder.join("running.lock"))?;
    if lock.try_lock().is_err() {
        return Ok(None);
    }
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let word = data_encoding::BASE64URL_NOPAD.encode(&rand::random::<[u8; 24]>());
    let about = folder.join("running.port");
    let _ = fs::remove_file(&about);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    write!(options.open(&about)?, "{} {word}", listener.local_addr()?.port())?;
    thread::spawn(move || {
        for connection in listener.incoming().flatten() {
            let _ = connection.set_read_timeout(Some(Duration::from_secs(2)));
            let mut lines = BufReader::new(io::Read::take(&connection, 4096)).lines().map_while(Result::ok);
            if lines.next().as_deref() == Some(word.as_str()) && let Some(message) = lines.next().as_deref().and_then(Message::read) {
                heard(message);
                let _ = (&connection).write_all(b"ok\n");
            }
        }
    });
    Ok(Some(Only { _lock: lock }))
}

/// Tells the copy that runs. False if it can't be reached.
pub fn tell(folder: &Path, message: &Message) -> bool {
    // It may only just have started.
    for _ in 0..20 {
        if try_telling(folder, message).is_ok() {
            return true;
        }
        thread::sleep(Duration::from_millis(100));
    }
    false
}

fn try_telling(folder: &Path, message: &Message) -> io::Result<()> {
    let about = fs::read_to_string(folder.join("running.port"))?;
    let (port, word) = about.split_once(' ').ok_or(io::ErrorKind::InvalidData)?;
    let port: u16 = port.parse().map_err(|_| io::ErrorKind::InvalidData)?;
    let mut connection = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
    connection.set_read_timeout(Some(Duration::from_secs(2)))?;
    writeln!(connection, "{word}\n{}", message.write())?;
    let mut answer = String::new();
    BufReader::new(connection).read_line(&mut answer)?;
    if answer == "ok\n" { Ok(()) } else { Err(io::ErrorKind::InvalidData.into()) }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;

    use super::*;

    #[test]
    fn a_second_copy_tells_the_first() {
        let folder = std::env::temp_dir().join(format!("purrlor-single-{}", rand::random::<u64>()));
        fs::create_dir_all(&folder).expect("a folder");
        let (to, from) = channel();
        let only = claim(&folder, move |message| to.send(message).expect("someone listens")).expect("claimed");
        assert!(only.is_some());
        assert!(claim(&folder, |_| {}).expect("asked").is_none(), "there is one already");
        for message in [Message::Show, Message::Open("/p/abc def".into()), Message::Quit] {
            assert!(tell(&folder, &message));
            assert_eq!(from.recv_timeout(Duration::from_secs(5)).ok(), Some(message));
        }
        // Someone who doesn't know the word is not heard.
        let port = fs::read_to_string(folder.join("running.port")).expect("there");
        let port: u16 = port.split(' ').next().and_then(|port| port.parse().ok()).expect("a port");
        let mut stranger = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).expect("connected");
        writeln!(stranger, "guess\nquit").expect("written");
        assert!(from.recv_timeout(Duration::from_millis(300)).is_err());
        drop(only);
        fs::remove_dir_all(&folder).ok();
    }
}
