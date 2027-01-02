//! Mail to people, which is only ever a code that confirms an address. Through the mail server an admin named.
use std::time::Duration;

use lettre::{
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
    address::Address,
    message::{Mailbox, header::ContentType},
    transport::smtp::{authentication::Credentials, client::{Tls, TlsParameters}},
};
use webauthn_rs::prelude::Url;

const PATIENCE: Duration = Duration::from_secs(20);

/// Where mail goes through, and who it says it is from.
#[derive(Clone)]
pub struct Mail {
    pub server: Url,
    pub user: String,
    pub password: String,
    pub from: String,
}

/// `smtps://mail.example` is encrypted from the start, `smtp://mail.example:587` once both have agreed on it.
pub fn is_server(text: &str) -> bool {
    Url::parse(text).is_ok_and(|url| matches!(url.scheme(), "smtp" | "smtps") && url.host_str().is_some_and(|host| !host.is_empty()) && url.username().is_empty() && url.password().is_none() && matches!(url.path(), "" | "/") && url.query().is_none() && url.fragment().is_none())
}

/// An address as it is kept, or nothing if it can't be one. Who owns it isn't known by that.
pub fn address(text: &str) -> Option<String> {
    let text = text.trim();
    let (_, domain) = text.rsplit_once('@')?;
    let fine = text.len() <= 254 && domain.contains('.') && !text.chars().any(|c| c.is_whitespace() || c.is_control() || "<>,;\"".contains(c));
    (fine && text.parse::<Address>().is_ok()).then(|| text.to_owned())
}

impl Mail {
    /// What went wrong is in words for an admin, and never has the password in it.
    pub async fn send(&self, to: &str, subject: &str, text: &str) -> Result<(), String> {
        let broken = |error: &dyn std::error::Error| {
            let mut said = error.to_string();
            let mut why = error.source();
            while let Some(error) = why {
                said = format!("{said}: {error}");
                why = error.source();
            }
            said
        };
        let from: Address = self.from.parse().map_err(|_| "the address that mail is sent from isn't one")?;
        let to: Address = to.parse().map_err(|_| "that isn't an address")?;
        let message = Message::builder().from(Mailbox::new(Some("Purrlor".into()), from)).to(Mailbox::new(None, to)).subject(subject).header(ContentType::TEXT_PLAIN).body(text.to_owned()).map_err(|error| broken(&error))?;
        let host = self.server.host_str().unwrap_or_default();
        let tls = TlsParameters::new(host.to_owned()).map_err(|error| broken(&error))?;
        let (tls, port) = match self.server.scheme() {
            "smtps" => (Tls::Wrapper(tls), 465),
            // A password goes over an encrypted connection or not at all.
            _ if !self.user.is_empty() => (Tls::Required(tls), 587),
            _ => (Tls::Opportunistic(tls), 25),
        };
        let mut way = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(host).port(self.server.port().unwrap_or(port)).tls(tls).timeout(Some(PATIENCE));
        if !self.user.is_empty() {
            way = way.credentials(Credentials::new(self.user.clone(), self.password.clone()));
        }
        match tokio::time::timeout(2 * PATIENCE, way.build().send(message)).await {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(error)) => Err(broken(&error)),
            Err(_) => Err("it took too long to answer".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{address, is_server};

    #[test]
    fn addresses() {
        assert_eq!(address(" Luna@cats.example ").as_deref(), Some("Luna@cats.example"));
        for bad in ["", "luna", "luna@", "@cats.example", "luna@cats", "luna@cats.example\r\nBcc: all@cats.example", "a b@cats.example", "<luna@cats.example>", "a@b.example,c@d.example"] {
            assert_eq!(address(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn servers() {
        for good in ["smtp://mail.example", "smtp://mail.example:587", "smtps://mail.example", "smtp://10.0.0.3:25"] {
            assert!(is_server(good), "{good}");
        }
        for bad in ["", "mail.example", "https://mail.example", "smtp://", "smtp://me:secret@mail.example", "smtp://mail.example/x", "smtp://mail.example?a"] {
            assert!(!is_server(bad), "{bad}");
        }
    }
}
