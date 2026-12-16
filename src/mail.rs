//! Mail: the typed mail and the digest rendered as the PHP twin's `MailMessage` lines (pinned by
//! `mail.json`), the HTML and text bodies built from them, and the one-click unsubscribe links.

use std::fmt::Write;

use laravel::mail::{Mailable, Message};
use package_toolkit_for_rust_laravel::locale;
use package_toolkit_for_rust_laravel::reference::ModelRef;
use package_toolkit_for_rust_laravel::translation;
use serde_json::{Value, json};

use crate::NAMESPACE;
use crate::config::{NotificationsConfig, framework};
use crate::enums::{Channel, DigestFrequency};
use crate::error::{NotificationsError, Result};
use crate::host::Host;
use crate::types::{MailContent, NotificationPayload, NotificationType, app_name};

/// Digest lines grouped by context heading, then category: `(heading, [(category, [(line, url)])])`.
pub type DigestGroups = Vec<(String, Vec<(String, Vec<(String, Option<String>)>)>)>;

/// A url when it is `http(s)` with a host and at most 2048 bytes (PHP `Urls::safe`).
#[must_use]
pub fn safe_url(url: Option<&str>) -> Option<String> {
    let url = url?;
    if url.is_empty() || url.len() > 2048 {
        return None;
    }
    let (scheme, rest) = url.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority
        .rsplit('@')
        .next()
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("");
    if host.is_empty() {
        return None;
    }
    Some(url.to_owned())
}

pub(crate) fn line(key: &str, replace: &[(&str, &str)]) -> String {
    translation::trans_with(&format!("{NAMESPACE}::{key}"), replace)
}

pub(crate) fn choice(key: &str, count: i64, replace: &[(&str, &str)]) -> String {
    translation::choice(&format!("{NAMESPACE}::{key}"), count, replace)
}

/// Runs `render` in `recipient`'s preferred locale (else the current one).
pub fn in_locale<T>(recipient: &Host, render: impl FnOnce() -> T) -> T {
    match recipient.locale().filter(|preferred| !preferred.is_empty()) {
        Some(preferred) => locale::using(&preferred, render),
        None => render(),
    }
}

/// The greeting: `Hello Ann,`, or `Hello,` without a name.
#[must_use]
pub fn greeting(recipient: &Host) -> String {
    // The model's own name (`NotificationModel::notification_name`), as PHP greets `$notifiable->name`
    // through the accessor a host overrides.
    let name = recipient.name().unwrap_or_default().trim().to_owned();
    if name.is_empty() {
        line("mail.greeting_anonymous", &[])
    } else {
        line("mail.greeting", &[("name", &name)])
    }
}

fn footer(message: MailContent, kind: Option<&dyn NotificationType>, config: &NotificationsConfig) -> MailContent {
    if kind.is_some_and(NotificationType::mandatory) {
        return message.line(line("mail.mandatory_footer", &[]));
    }
    match config.preferences_url() {
        Some(url) => message.line(line("mail.preferences_footer", &[("url", &url)])),
        None => message,
    }
}

/// Whether mail about `subject` is minimal.
pub(crate) fn minimal(kind: &dyn NotificationType, subject: Option<&Host>, config: &NotificationsConfig) -> bool {
    config.minimal_for_sensitive && kind.sensitive(subject)
}

/// The typed mail (PHP `MailRenderer::typed`), in the current locale.
#[must_use]
pub fn typed(kind: &dyn NotificationType, payload: &NotificationPayload, config: &NotificationsConfig) -> MailContent {
    let url = safe_url(kind.url(payload).as_deref());
    let message = if minimal(kind, payload.subject.as_ref(), config) {
        let mut message = MailContent::new(kind.minimal_title())
            .greeting(greeting(&payload.recipient))
            .line(line("mail.minimal_line", &[("app", &app_name())]));
        if let Some(url) = url {
            message = message.action(kind.action_text(payload), url);
        }
        footer(message, Some(kind), config)
    } else {
        let title = kind.title(payload);
        let mut message = MailContent::new(title.clone()).greeting(greeting(&payload.recipient));
        message = message.line(kind.body(payload).unwrap_or(title));
        if payload.count > 1 {
            let more = payload.count - 1;
            message = message.line(choice("mail.more_updates", more, &[("count", &more.to_string())]));
        }
        if let Some(url) = url {
            message = message.action(kind.action_text(payload), url);
        }
        kind.mail(footer(message, Some(kind), config), payload)
    };
    unsubscribe_headers(message, &payload.recipient.reference(), kind, config)
}

/// One digest line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DigestLine {
    /// The context label (empty: none).
    pub context: String,
    /// The category label.
    pub category: String,
    /// The line.
    pub line: String,
    /// Its url.
    pub url: Option<String>,
}

/// A rendered digest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DigestMail {
    /// The lines (subject, greeting, intro, more, footer).
    pub content: MailContent,
    /// The grouped lines: context, then category.
    pub groups: DigestGroups,
    /// The heading of entries without a context.
    pub no_context: String,
}

/// The digest (PHP `DigestRenderer::render`): `count` entries, the first `max` of them listed.
#[must_use]
pub fn digest(
    recipient: &Host,
    frequency: DigestFrequency,
    lines: Vec<DigestLine>,
    count: usize,
    config: &NotificationsConfig,
) -> DigestMail {
    let max = usize::try_from(config.digest_max_items.get()).unwrap_or(50);
    let mut groups: DigestGroups = Vec::new();
    for entry in lines.into_iter().take(max) {
        let position = groups.iter().position(|(context, _)| *context == entry.context);
        let context = if let Some(position) = position {
            &mut groups[position].1
        } else {
            groups.push((entry.context.clone(), Vec::new()));
            let last = groups.len() - 1;
            &mut groups[last].1
        };
        let position = context.iter().position(|(category, _)| *category == entry.category);
        match position {
            Some(position) => context[position].1.push((entry.line, entry.url)),
            None => context.push((entry.category, vec![(entry.line, entry.url)])),
        }
    }
    let total = i64::try_from(count).unwrap_or(i64::MAX);
    let subject = choice(
        &format!("digest.subject_{}", frequency.as_str()),
        total,
        &[("count", &total.to_string()), ("app", &app_name())],
    );
    let mut content = MailContent::new(subject).greeting(greeting(recipient)).line(choice(
        "digest.intro",
        total,
        &[("count", &total.to_string())],
    ));
    if count > max {
        let more = i64::try_from(count - max).unwrap_or(i64::MAX);
        content
            .outro
            .push(choice("digest.and_more", more, &[("count", &more.to_string())]));
    }
    if let Some(url) = config.preferences_url() {
        content.outro.push(line("mail.preferences_footer", &[("url", &url)]));
    }
    DigestMail {
        content,
        groups,
        no_context: line("digest.no_context", &[]),
    }
}

pub(crate) fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#039;"),
            other => escaped.push(other),
        }
    }
    escaped
}

/// The mail the package sends: its lines rendered to HTML and text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotificationMail {
    /// The type key (`digest` for a digest).
    pub kind: String,
    /// The lines.
    pub content: MailContent,
    /// A digest's groups.
    pub groups: DigestGroups,
    /// The digest's "other" heading.
    pub no_context: String,
}

impl NotificationMail {
    /// A typed mail.
    #[must_use]
    pub fn typed(kind: &str, content: MailContent) -> Self {
        Self {
            kind: kind.to_owned(),
            content,
            groups: Vec::new(),
            no_context: String::new(),
        }
    }

    /// A digest mail.
    #[must_use]
    pub fn digest(digest: DigestMail) -> Self {
        Self {
            kind: "digest".to_owned(),
            content: digest.content,
            groups: digest.groups,
            no_context: digest.no_context,
        }
    }

    /// The text body.
    #[must_use]
    pub fn text(&self) -> String {
        let mut out = Vec::new();
        if let Some(greeting) = &self.content.greeting {
            out.push(greeting.clone());
        }
        out.extend(self.content.intro.iter().cloned());
        for (context, categories) in &self.groups {
            out.push(if context.is_empty() {
                self.no_context.clone()
            } else {
                context.clone()
            });
            for (category, lines) in categories {
                out.push(format!("{category}:"));
                for (text, url) in lines {
                    out.push(
                        url.as_ref()
                            .map_or_else(|| format!("- {text}"), |url| format!("- {text}: {url}")),
                    );
                }
            }
        }
        if let Some((text, url)) = &self.content.action {
            out.push(format!("{text}: {url}"));
        }
        out.extend(self.content.outro.iter().cloned());
        out.join("\n\n")
    }

    /// The HTML body.
    #[must_use]
    pub fn html(&self) -> String {
        let mut body = String::new();
        if let Some(greeting) = &self.content.greeting {
            _ = write!(body, "<h1>{}</h1>", escape(greeting));
        }
        for text in &self.content.intro {
            _ = write!(body, "<p>{}</p>", escape(text));
        }
        for (context, categories) in &self.groups {
            let heading = if context.is_empty() { &self.no_context } else { context };
            _ = write!(body, "<h2>{}</h2>", escape(heading));
            for (category, lines) in categories {
                _ = write!(body, "<h3>{}</h3><ul>", escape(category));
                for (text, url) in lines {
                    match url {
                        Some(url) => _ = write!(body, "<li><a href=\"{}\">{}</a></li>", escape(url), escape(text)),
                        None => _ = write!(body, "<li>{}</li>", escape(text)),
                    }
                }
                body.push_str("</ul>");
            }
        }
        if let Some((text, url)) = &self.content.action {
            _ = write!(
                body,
                "<p><a href=\"{}\" style=\"display:inline-block;padding:8px 18px;background:#1c1917;color:#fff;border-radius:4px;text-decoration:none\">{}</a></p>",
                escape(url),
                escape(text)
            );
        }
        for text in &self.content.outro {
            _ = write!(body, "<p>{}</p>", escape(text));
        }
        format!(
            "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>{}</title></head><body style=\"font-family:system-ui,sans-serif;color:#1c1917\">{body}</body></html>",
            escape(&self.content.subject)
        )
    }
}

impl Mailable for NotificationMail {
    fn build(&self) -> laravel::Result<Message> {
        let mut message = Message::new()
            .subject(self.content.subject.clone())
            .html(self.html())
            .text(self.text());
        for (name, value) in &self.content.headers {
            message = message.header(name.clone(), value.clone());
        }
        Ok(message)
    }
}

/// A recipient and type named by an unsubscribe link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnsubscribeClaim {
    /// The recipient.
    pub recipient: ModelRef,
    /// The type key.
    pub kind: String,
}

const TOKEN_VERSION: i64 = 1;

fn base64url(value: &str) -> String {
    value.trim_end_matches('=').replace('+', "-").replace('/', "_")
}

/// An unsubscribe token for `recipient` and `kind`: the PHP twin's encrypted payload
/// (`{"v":1,"r":morph,"i":id,"t":type,"e":expiry|null}`), base64url without padding.
pub fn issue_token(recipient: &ModelRef, kind: &str, config: &NotificationsConfig) -> Result<String> {
    let expires = config
        .list_unsubscribe_ttl()
        .map(|ttl| crate::now().as_second().saturating_add(ttl.total_seconds()));
    let payload = json!({"v": TOKEN_VERSION, "r": recipient.kind, "i": recipient.id, "t": kind, "e": expires});
    if laravel::context::Context::current().is_none() {
        return Err(NotificationsError::InvalidUnsubscribeToken);
    }
    Ok(base64url(&laravel::crypt::encrypt_string(&payload.to_string())?))
}

/// Reads a token: tampered, foreign or expired ones fail with
/// [`NotificationsError::InvalidUnsubscribeToken`].
pub fn read_token(token: &str) -> Result<UnsubscribeClaim> {
    let invalid = || NotificationsError::InvalidUnsubscribeToken;
    if token.is_empty()
        || token.len() > 2048
        || !token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Err(invalid());
    }
    if laravel::context::Context::current().is_none() {
        return Err(invalid());
    }
    let mut encrypted = token.replace('-', "+").replace('_', "/");
    let padding = (4 - encrypted.len() % 4) % 4;
    encrypted.push_str(&"=".repeat(padding));
    let decrypted = laravel::crypt::decrypt_string(&encrypted).map_err(|_| invalid())?;
    let payload: Value = serde_json::from_str(&decrypted).map_err(|_| invalid())?;
    let recipient_kind = payload.get("r").and_then(Value::as_str).ok_or_else(invalid)?;
    let kind = payload.get("t").and_then(Value::as_str).ok_or_else(invalid)?;
    if payload.get("v").and_then(Value::as_i64) != Some(TOKEN_VERSION) {
        return Err(invalid());
    }
    // The recipient's key, as the token carried it (a number, or a canonical string).
    let id = match payload.get("i") {
        Some(Value::Number(number)) => {
            crate::key_types::user_key(&number.as_i64().ok_or_else(invalid)?.into()).ok_or_else(invalid)?
        }
        Some(Value::String(id)) => crate::key_types::user_key(&id.clone().into()).ok_or_else(invalid)?,
        _ => return Err(invalid()),
    };
    match payload.get("e") {
        None | Some(Value::Null) => {}
        Some(Value::Number(expires)) => {
            let expires = expires.as_i64().ok_or_else(invalid)?;
            if crate::now().as_second() > expires {
                return Err(invalid());
            }
        }
        Some(_) => return Err(invalid()),
    }
    Ok(UnsubscribeClaim {
        recipient: ModelRef::new(recipient_kind, id),
        kind: kind.to_owned(),
    })
}

/// The one-click unsubscribe url for `recipient` and `kind`, when links are on and the type's
/// mail can be switched off.
pub fn unsubscribe_url(
    recipient: &ModelRef,
    kind: &dyn NotificationType,
    config: &NotificationsConfig,
) -> Option<String> {
    if !config.list_unsubscribe || !crate::preferences::switchable(kind, Channel::Mail, config) {
        return None;
    }
    let token = issue_token(recipient, kind.key(), config).ok()?;
    let base = framework().map_or_else(|| "http://localhost".to_owned(), |config| config.app.url.clone());
    let prefix = config.routes_prefix.trim().trim_matches('/');
    Some(format!("{}/{prefix}/unsubscribe/{token}", base.trim_end_matches('/')))
}

fn unsubscribe_headers(
    message: MailContent,
    recipient: &ModelRef,
    kind: &dyn NotificationType,
    config: &NotificationsConfig,
) -> MailContent {
    let Some(url) = unsubscribe_url(recipient, kind, config) else {
        return message;
    };
    let one_click = url.to_ascii_lowercase().starts_with("https://");
    let mut message = message.header("List-Unsubscribe", format!("<{url}>"));
    if one_click {
        message = message.header("List-Unsubscribe-Post", "List-Unsubscribe=One-Click");
    }
    message
}

/// What redeeming an unsubscribe link did.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct UnsubscribeResult {
    /// The outcome.
    pub outcome: crate::enums::UnsubscribeOutcome,
    /// The type key.
    pub kind: String,
    /// The recipient, when still there.
    pub recipient: Option<ModelRef>,
}

/// Redeems a token (PHP `RedeemUnsubscribeAction`): mail of the type goes off for its recipient.
pub(crate) async fn redeem(token: &str) -> Result<UnsubscribeResult> {
    use crate::enums::UnsubscribeOutcome;
    let claim = read_token(token)?;
    let config = NotificationsConfig::current();
    let types = crate::types::TypeRegistry::current().await;
    let recipient = crate::host::HostModels::current()
        .await
        .load_live(&claim.recipient)
        .await?;
    let (Some(recipient), Some(kind)) = (recipient, types.get(&claim.kind)) else {
        return Ok(UnsubscribeResult {
            outcome: UnsubscribeOutcome::Gone,
            kind: claim.kind,
            recipient: None,
        });
    };
    let reference = recipient.reference();
    let result = |outcome| UnsubscribeResult {
        outcome,
        kind: kind.key().to_owned(),
        recipient: Some(reference.clone()),
    };
    if !kind.channels().contains(&Channel::Mail)
        || !crate::preferences::enabled(kind.as_ref(), Channel::Mail, &reference, &config).await?
    {
        return Ok(result(UnsubscribeOutcome::AlreadyUnsubscribed));
    }
    if !crate::preferences::switchable(kind.as_ref(), Channel::Mail, &config) {
        return Ok(result(UnsubscribeOutcome::Required));
    }
    Box::pin(crate::actions::SetChannelPreference::new().execute(
        &reference,
        kind.key(),
        &[Channel::Mail],
        Some(false),
    ))
    .await?;
    Ok(result(UnsubscribeOutcome::Unsubscribed))
}
