//! The JSON API and the one-click unsubscribe pages (PHP `routes/api.php`, `routes/unsubscribe.php`
//! and their controllers). Laravel Rust packages can't add authenticated routes on their own, so
//! the host mounts them, outside the `/api` prefix like the PHP twin's (`/notifications/inbox`,
//! and the unsubscribe links the mails carry):
//!
//! ```ignore
//! .with_routing(|routing, _| {
//!     routing.routes(|route| {
//!         route.middleware(Authenticate).group(notifications_for_rust_laravel::http::routes::<User>);
//!         notifications_for_rust_laravel::http::unsubscribe_routes(route);
//!     });
//! })
//! ```
//!
//! Every API endpoint acts on the authenticated user (there is no recipient parameter). A package
//! error answers `{"message", "code"}` with its status, like the PHP twin.

use std::collections::BTreeMap;
use std::sync::Arc;

use laravel::auth::{Authenticatable, Authenticated};
use laravel::http::{Json, Request, Response, StatusCode, header};
use laravel::routing::{Params, Router};
use package_toolkit_for_rust_laravel::reference::ModelRef;
use serde_json::{Map, Value, json};

use crate::config::NotificationsConfig;
use crate::enums::{DigestFrequency, UnsubscribeOutcome};
use crate::error::NotificationsError;
use crate::handles::{InboxHandle, PreferencesHandle};
use crate::host::{Host, NotificationModel, host};
use crate::inbox::InboxStatus;
use crate::mail::{escape, in_locale, line};
use crate::preferences::{DigestPreferenceData, PreferencesUpdate};
use crate::time::{QuietHours, is_time};
use crate::types::TypeRegistry;

/// A user the API serves: a registered notification model that can log in.
pub trait ApiUser: NotificationModel + Authenticatable {}

impl<U: NotificationModel + Authenticatable> ApiUser for U {}

/// Mounts the JSON API under `NOTIFICATIONS_ROUTES_PREFIX` (default `notifications`).
pub fn routes<U: ApiUser>(router: &mut Router) {
    let prefix = format!(
        "/{}",
        NotificationsConfig::current().routes_prefix.trim().trim_matches('/')
    );
    router.prefix(&prefix).group(|route| {
        route.get("/inbox", index::<U>);
        route.get("/inbox/counts", counts::<U>);
        route.post("/inbox/read-all", read_all::<U>);
        route.post("/inbox/{item}/read", read::<U>);
        route.delete("/inbox/{item}/read", unread::<U>);
        route.post("/inbox/{item}/archive", archive::<U>);
        route.delete("/inbox/{item}/archive", unarchive::<U>);
        route.delete("/inbox/{item}", destroy::<U>);
        route.post("/inbox/{item}/acknowledge", acknowledge::<U>);
        route.get("/preferences", show_preferences::<U>);
        route.patch("/preferences", update_preferences::<U>);
        route.get("/types", types::<U>);
    });
}

/// Mounts the unsubscribe pages (`GET`/`POST {prefix}/unsubscribe/{token}`). The token is the
/// credential: no login, no session, no CSRF (a mail client POSTs without either). `GET` only
/// shows a confirmation page, so link scanners never unsubscribe anyone.
pub fn unsubscribe_routes(router: &mut Router) {
    let prefix = format!(
        "/{}",
        NotificationsConfig::current().routes_prefix.trim().trim_matches('/')
    );
    router.prefix(&prefix).group(|route| {
        route.get("/unsubscribe/{token}", unsubscribe_show);
        route.post("/unsubscribe/{token}", unsubscribe_store);
    });
}

/// A package error as `{"message", "code"}` with its status; a framework error as itself.
fn failure(error: NotificationsError) -> laravel::Result<Response> {
    match error {
        NotificationsError::Framework(error) => Err(error),
        error => {
            let status = StatusCode::from_u16(error.http_status()).unwrap_or(StatusCode::UNPROCESSABLE_ENTITY);
            Ok(respond(
                status,
                &json!({"message": error.to_string(), "code": error.code()}),
            ))
        }
    }
}

fn respond(status: StatusCode, body: &Value) -> Response {
    let mut response = laravel::http::IntoResponse::into_response(Json(body.clone()));
    *response.status_mut() = status;
    response
}

fn ok(body: &Value) -> Response {
    respond(StatusCode::OK, body)
}

fn guarded(result: Result<Response, NotificationsError>) -> laravel::Result<Response> {
    result.or_else(failure)
}

fn user_of<U: ApiUser>(user: &Authenticated<U>) -> (Host, ModelRef) {
    let viewer = host(user.0.clone());
    let reference = viewer.reference();
    (viewer, reference)
}

/// `{item}` as a key of this build's type, in its canonical spelling; anything else is a missing
/// item (PHP's 404 for `"05"`, or a UUID route segment in a bigint build).
fn item_id(raw: &str) -> Result<crate::NotificationId, NotificationsError> {
    crate::key_types::notification_id(raw).ok_or(NotificationsError::InboxItemNotFound)
}

fn query_pairs(request: &Request) -> BTreeMap<String, String> {
    form_urlencoded::parse(request.uri().query().unwrap_or("").as_bytes())
        .into_owned()
        .collect()
}

fn invalid(errors: Vec<(String, String)>) -> Response {
    let first = errors.first().map_or_default(|(_, message)| message.clone());
    let more = errors.len().saturating_sub(1);
    let message = match more {
        0 => first,
        1 => format!("{first} (and 1 more error)"),
        more => format!("{first} (and {more} more errors)"),
    };
    let mut fields = Map::new();
    for (field, message) in errors {
        let entry = fields.entry(field).or_insert_with(|| Value::Array(Vec::new()));
        if let Value::Array(messages) = entry {
            messages.push(Value::String(message));
        }
    }
    respond(
        StatusCode::UNPROCESSABLE_ENTITY,
        &json!({"message": message, "errors": fields}),
    )
}

fn body_of(body: &str) -> Result<Map<String, Value>, Response> {
    if body.trim().is_empty() {
        return Ok(Map::new());
    }
    match serde_json::from_str::<Value>(body) {
        Ok(Value::Object(map)) => Ok(map),
        _ => Err(invalid(vec![(
            "body".into(),
            "The request body must be a JSON object.".into(),
        )])),
    }
}

fn string_field(value: Option<&Value>, field: &str, max: usize, errors: &mut Vec<(String, String)>) -> Option<String> {
    match value {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) if text.chars().count() <= max => Some(text.clone()).filter(|text| !text.is_empty()),
        Some(Value::String(_)) => {
            errors.push((
                field.to_owned(),
                format!("The {field} field must not be greater than {max} characters."),
            ));
            None
        }
        Some(_) => {
            errors.push((field.to_owned(), format!("The {field} field must be a string.")));
            None
        }
    }
}

async fn item_response(
    inbox: &InboxHandle,
    viewer: &Host,
    item: crate::NotificationId,
) -> Result<Response, NotificationsError> {
    let found = inbox.find(item).await?;
    Ok(ok(
        &json!({"data": crate::resources::inbox_item(&found, Some(viewer)).await?}),
    ))
}

/// `GET inbox`: a page of items, `?filter[status|context|category|type]=…&per_page=…`.
pub async fn index<U: ApiUser>(user: Authenticated<U>, request: Request) -> laravel::Result<Response> {
    let (viewer, reference) = user_of(&user);
    let query = query_pairs(&request);
    let config = NotificationsConfig::current();
    let mut errors = Vec::new();
    let filter = |key: &str| {
        query
            .get(&format!("filter[{key}]"))
            .filter(|value| !value.is_empty())
            .cloned()
    };
    let status = filter("status");
    if let Some(status) = &status
        && InboxStatus::from_value(status).is_none()
    {
        errors.push((
            "filter.status".to_owned(),
            "The selected filter.status is invalid.".to_owned(),
        ));
    }
    for (key, max) in [("context", 191), ("category", 100), ("type", 100)] {
        if filter(key).is_some_and(|value| value.chars().count() > max) {
            errors.push((
                format!("filter.{key}"),
                format!("The filter.{key} field must not be greater than {max} characters."),
            ));
        }
    }
    let per_page = match query.get("per_page") {
        None => None,
        Some(raw) => match raw.parse::<i64>() {
            Ok(value) if (1..=config.max_per_page.get()).contains(&value) => Some(value),
            _ => {
                errors.push((
                    "per_page".to_owned(),
                    format!(
                        "The per page field must be an integer between 1 and {}.",
                        config.max_per_page.get()
                    ),
                ));
                None
            }
        },
    };
    let page = query
        .get("page")
        .and_then(|page| page.parse::<u64>().ok())
        .filter(|page| *page > 0);
    if !errors.is_empty() {
        return Ok(invalid(errors));
    }
    let mut inbox = InboxHandle::new(reference);
    inbox = match status.as_deref() {
        Some("unread") => inbox.unread(),
        Some("read") => inbox.read(),
        Some("archived") => inbox.archived(),
        Some("all") => inbox.with_archived(),
        _ => inbox,
    };
    if let Some(context) = filter("context") {
        inbox = inbox.in_context(crate::host::Context::key(context));
    }
    if let Some(category) = filter("category") {
        inbox = inbox.category(category);
    }
    if let Some(kind) = filter("type") {
        inbox = inbox.kind(kind);
    }
    let paginator = inbox.paginate(per_page, page).await.map_err(laravel::Error::from)?;
    let mut items = Vec::with_capacity(paginator.items().len());
    for item in paginator.items() {
        items.push(
            crate::resources::inbox_item(item, Some(&viewer))
                .await
                .map_err(laravel::Error::from)?,
        );
    }
    let mut serialized = serde_json::to_value(&paginator).map_err(laravel::Error::from)?;
    let take = |key: &str, serialized: &mut Value| serialized.get_mut(key).map_or(Value::Null, Value::take);
    let links = json!({
        "first": take("first_page_url", &mut serialized),
        "last": take("last_page_url", &mut serialized),
        "prev": take("prev_page_url", &mut serialized),
        "next": take("next_page_url", &mut serialized),
    });
    let meta = json!({
        "current_page": take("current_page", &mut serialized),
        "from": take("from", &mut serialized),
        "last_page": take("last_page", &mut serialized),
        "links": take("links", &mut serialized),
        "path": take("path", &mut serialized),
        "per_page": take("per_page", &mut serialized),
        "to": take("to", &mut serialized),
        "total": take("total", &mut serialized),
    });
    Ok(ok(&json!({"data": items, "links": links, "meta": meta})))
}

/// `GET inbox/counts`.
pub async fn counts<U: ApiUser>(user: Authenticated<U>) -> laravel::Result<Response> {
    let (_, reference) = user_of(&user);
    let counts = InboxHandle::new(reference)
        .counts()
        .await
        .map_err(laravel::Error::from)?;
    Ok(ok(&json!({"data": crate::resources::counts(&counts)})))
}

/// `POST inbox/read-all` with `{context?, category?, type?}`: `{"marked": n}`.
pub async fn read_all<U: ApiUser>(user: Authenticated<U>, body: String) -> laravel::Result<Response> {
    let (_, reference) = user_of(&user);
    let input = match body_of(&body) {
        Ok(input) => input,
        Err(response) => return Ok(response),
    };
    let mut errors = Vec::new();
    let context = string_field(input.get("context"), "context", 191, &mut errors);
    let category = string_field(input.get("category"), "category", 100, &mut errors);
    let kind = string_field(input.get("type"), "type", 100, &mut errors);
    if !errors.is_empty() {
        return Ok(invalid(errors));
    }
    let mut inbox = InboxHandle::new(reference);
    if let Some(kind) = kind {
        inbox = inbox.kind(kind);
    }
    if let Some(context) = context {
        inbox = inbox.in_context(crate::host::Context::key(context));
    }
    if let Some(category) = category {
        inbox = inbox.category(category);
    }
    let marked = inbox.mark_all_read().await.map_err(laravel::Error::from)?;
    Ok(ok(&json!({"marked": marked})))
}

macro_rules! item_endpoint {
    ($(#[$doc:meta])* $name:ident, $method:ident) => {
        $(#[$doc])*
        pub async fn $name<U: ApiUser>(user: Authenticated<U>, Params(item): Params<String>) -> laravel::Result<Response> {
            let (viewer, reference) = user_of(&user);
            guarded(
                async {
                    let item = item_id(&item)?;
                    let inbox = InboxHandle::new(reference);
                    let found = inbox.find(item).await?;
                    inbox.$method(found.id).await?;
                    item_response(&inbox, &viewer, found.id).await
                }
                .await,
            )
        }
    };
}

item_endpoint!(
    /// `POST inbox/{item}/read`.
    read,
    mark_read
);
item_endpoint!(
    /// `DELETE inbox/{item}/read`.
    unread,
    mark_unread
);
item_endpoint!(
    /// `POST inbox/{item}/archive`.
    archive,
    archive
);
item_endpoint!(
    /// `DELETE inbox/{item}/archive`.
    unarchive,
    unarchive
);

/// `DELETE inbox/{item}`: `204`.
pub async fn destroy<U: ApiUser>(user: Authenticated<U>, Params(item): Params<String>) -> laravel::Result<Response> {
    let (_, reference) = user_of(&user);
    guarded(
        async {
            let item = item_id(&item)?;
            let inbox = InboxHandle::new(reference);
            let found = inbox.find(item).await?;
            inbox.delete(found.id).await?;
            let mut response = laravel::http::IntoResponse::into_response(());
            *response.status_mut() = StatusCode::NO_CONTENT;
            Ok(response)
        }
        .await,
    )
}

/// `POST inbox/{item}/acknowledge`: acknowledges the item's subject for the user;
/// `{"acknowledged": n}`.
pub async fn acknowledge<U: ApiUser>(
    user: Authenticated<U>,
    Params(item): Params<String>,
) -> laravel::Result<Response> {
    let (viewer, reference) = user_of(&user);
    guarded(
        async {
            let item = item_id(&item)?;
            let found = InboxHandle::new(reference.clone()).find(item).await?;
            let Some(subject_ref) = found.subject() else {
                return Ok(ok(&json!({"acknowledged": 0})));
            };
            let types = TypeRegistry::current().await;
            let kind = types.get(&found.kind);
            let subject = crate::host::HostModels::current().await.load(&subject_ref).await?;
            let allowed = match (&kind, &subject) {
                (Some(kind), Some(subject)) => {
                    let subject = crate::sending::present(kind.as_ref(), Some(Arc::clone(subject)));
                    subject.is_some() && crate::sending::allows(kind.as_ref(), &viewer, subject.as_ref(), true).await?
                }
                _ => false,
            };
            if !allowed {
                return Err(NotificationsError::InboxItemNotFound);
            }
            // An escalation level with its own type writes items of that type, but its chain is
            // stored under the original type: acknowledge what the item's reminder row belongs to.
            let reminder_kind = match found.reminder_id {
                Some(id) => crate::models::NotificationReminder::query()
                    .filter(crate::models::NotificationReminder::id.eq(id))
                    .first()
                    .await?
                    .map(|reminder| reminder.notification_type),
                None => None,
            };
            let kind = reminder_kind.unwrap_or(found.kind);
            let acknowledged = crate::notifications()
                .await?
                .acknowledge(&subject_ref, Some(&kind), Some(&reference))
                .await?;
            Ok(ok(&json!({"acknowledged": acknowledged})))
        }
        .await,
    )
}

/// `GET preferences`.
pub async fn show_preferences<U: ApiUser>(user: Authenticated<U>) -> laravel::Result<Response> {
    let (_, reference) = user_of(&user);
    let overview = PreferencesHandle::new(reference)
        .overview()
        .await
        .map_err(laravel::Error::from)?;
    Ok(ok(&json!({"data": crate::resources::preferences(&overview)})))
}

fn channel_map(
    value: Option<&Value>,
    field: &str,
    errors: &mut Vec<(String, String)>,
) -> BTreeMap<String, BTreeMap<String, bool>> {
    let mut map = BTreeMap::new();
    match value {
        None => {}
        Some(Value::Object(entries)) => {
            for (key, channels) in entries {
                let Value::Object(channels) = channels else {
                    errors.push((
                        format!("{field}.{key}"),
                        format!("The {field}.{key} field must be an array."),
                    ));
                    continue;
                };
                for (channel, enabled) in channels {
                    if !["inbox", "mail"].contains(&channel.as_str()) {
                        errors.push((
                            format!("{field}.{key}"),
                            format!("The {field}.{key} field must be an array."),
                        ));
                        continue;
                    }
                    let enabled = match enabled {
                        Value::Bool(enabled) => Some(*enabled),
                        Value::Number(number) if number.as_i64() == Some(1) => Some(true),
                        Value::Number(number) if number.as_i64() == Some(0) => Some(false),
                        Value::String(text) if text == "1" || text == "true" => Some(true),
                        Value::String(text) if text == "0" || text == "false" => Some(false),
                        _ => None,
                    };
                    match enabled {
                        Some(enabled) => {
                            map.entry(key.clone())
                                .or_insert_with(BTreeMap::new)
                                .insert(channel.clone(), enabled);
                        }
                        None => errors.push((
                            format!("{field}.{key}.{channel}"),
                            format!("The {field}.{key}.{channel} field must be true or false."),
                        )),
                    }
                }
            }
        }
        Some(_) => errors.push((field.to_owned(), format!("The {field} field must be an array."))),
    }
    map
}

/// The update a PATCH body asks for, or the validation errors (PHP `UpdatePreferencesRequest`).
fn to_update(input: &Map<String, Value>) -> Result<PreferencesUpdate, Vec<(String, String)>> {
    let mut errors = Vec::new();
    let channels = channel_map(input.get("channels"), "channels", &mut errors);
    let categories = channel_map(input.get("categories"), "categories", &mut errors);
    let digest = match input.get("digest") {
        None => None,
        Some(Value::Object(digest)) => {
            let frequency = digest
                .get("frequency")
                .and_then(Value::as_str)
                .and_then(DigestFrequency::from_value);
            if frequency.is_none() {
                errors.push((
                    "digest.frequency".into(),
                    "The selected digest.frequency is invalid.".into(),
                ));
            }
            let time = match digest.get("time") {
                None | Some(Value::Null) => None,
                Some(Value::String(time)) if is_time(time) => Some(time.clone()),
                Some(_) => {
                    errors.push((
                        "digest.time".into(),
                        "The digest.time field must match the format H:i.".into(),
                    ));
                    None
                }
            };
            frequency.map(|frequency| DigestPreferenceData { frequency, time })
        }
        Some(_) => {
            errors.push(("digest".into(), "The digest field must be an array.".into()));
            None
        }
    };
    let quiet_hours = match input.get("quiet_hours") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::Object(quiet)) => {
            let mut time = |field: &str| match quiet.get(field) {
                Some(Value::String(time)) if is_time(time) => Some(time.clone()),
                _ => {
                    errors.push((
                        format!("quiet_hours.{field}"),
                        format!("The quiet_hours.{field} field must match the format H:i."),
                    ));
                    None
                }
            };
            let (start, end) = (time("start"), time("end"));
            match (start, end) {
                (Some(start), Some(end)) => Some(Some(QuietHours { start, end })),
                _ => None,
            }
        }
        Some(_) => {
            errors.push(("quiet_hours".into(), "The quiet hours field must be an array.".into()));
            None
        }
    };
    let timezone = match input.get("timezone") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(timezone)) if timezone.is_empty() => Some(None),
        Some(Value::String(timezone)) if crate::preferences::valid_timezone(timezone) => Some(Some(timezone.clone())),
        Some(_) => {
            errors.push(("timezone".into(), "The timezone field must be a valid timezone.".into()));
            None
        }
    };
    if errors.is_empty() {
        Ok(PreferencesUpdate {
            channels,
            categories,
            digest,
            quiet_hours,
            timezone,
        })
    } else {
        Err(errors)
    }
}

/// `PATCH preferences` with `{channels?, categories?, digest?, quiet_hours?, timezone?}`.
pub async fn update_preferences<U: ApiUser>(user: Authenticated<U>, body: String) -> laravel::Result<Response> {
    let (_, reference) = user_of(&user);
    let input = match body_of(&body) {
        Ok(input) => input,
        Err(response) => return Ok(response),
    };
    let update = match to_update(&input) {
        Ok(update) => update,
        Err(errors) => return Ok(invalid(errors)),
    };
    let problems =
        crate::preferences::problems(&update, &TypeRegistry::current().await, &NotificationsConfig::current());
    if !problems.is_empty() {
        return Ok(invalid(
            problems
                .into_iter()
                .map(|(field, problem)| (field, problem.to_string()))
                .collect(),
        ));
    }
    guarded(
        async {
            let handle = PreferencesHandle::new(reference);
            handle.update(&update).await?;
            Ok(ok(
                &json!({"data": crate::resources::preferences(&handle.overview().await?)}),
            ))
        }
        .await,
    )
}

/// `GET types`.
pub async fn types<U: ApiUser>(user: Authenticated<U>) -> laravel::Result<Response> {
    let _ = user;
    let definitions: Vec<Value> = TypeRegistry::current()
        .await
        .definitions()
        .iter()
        .map(crate::resources::kind)
        .collect();
    Ok(ok(&json!({"data": definitions})))
}

fn page(recipient: Option<&Host>, message: &str, confirm: bool, status: StatusCode) -> Response {
    let render = || {
        let title = line("unsubscribe.title", &[]);
        let locale = package_toolkit_for_rust_laravel::locale::current();
        let button = if confirm {
            format!(
                "    <form method=\"post\">\n        <input type=\"hidden\" name=\"List-Unsubscribe\" value=\"One-Click\">\n        <button type=\"submit\">{}</button>\n    </form>\n",
                escape(&line("unsubscribe.button", &[]))
            )
        } else {
            String::new()
        };
        let hint = if confirm {
            format!(
                "    <p><small>{}</small></p>\n",
                escape(&line("unsubscribe.confirm_hint", &[]))
            )
        } else {
            String::new()
        };
        format!(
            "<!DOCTYPE html>\n<html lang=\"{locale}\">\n<head>\n    <meta charset=\"utf-8\">\n    <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n    <meta name=\"robots\" content=\"noindex\">\n    <title>{title}</title>\n    <style>\n        body {{ margin: 0; font-family: system-ui, -apple-system, \"Segoe UI\", Roboto, sans-serif; background: #f5f5f4; color: #1c1917; }}\n        main {{ max-width: 32rem; margin: 4rem auto; padding: 2rem; background: #fff; border-radius: .5rem; }}\n        h1 {{ font-size: 1.25rem; margin: 0 0 1rem; }}\n        p {{ line-height: 1.5; }}\n        button {{ font: inherit; padding: .6rem 1.2rem; border: 0; border-radius: .375rem; background: #1c1917; color: #fff; cursor: pointer; }}\n    </style>\n</head>\n<body>\n<main>\n    <h1>{title}</h1>\n    <p>{message}</p>\n{button}{hint}</main>\n</body>\n</html>\n",
            locale = escape(&locale),
            title = escape(&title),
            message = escape(message),
        )
    };
    let body = match recipient {
        Some(recipient) => in_locale(recipient, render),
        None => render(),
    };
    let mut response = laravel::http::IntoResponse::into_response(body);
    *response.status_mut() = status;
    let headers = response.headers_mut();
    for (name, value) in [
        (header::CONTENT_TYPE, "text/html; charset=UTF-8"),
        (header::CACHE_CONTROL, "no-store"),
        (header::REFERRER_POLICY, "no-referrer"),
    ] {
        headers.insert(name, laravel::http::HeaderValue::from_static(value));
    }
    headers.insert("x-robots-tag", laravel::http::HeaderValue::from_static("noindex"));
    response
}

fn valid_token(token: &str) -> bool {
    !token.is_empty()
        && token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

fn error_page(error: NotificationsError) -> laravel::Result<Response> {
    match error {
        NotificationsError::Framework(error) => Err(error),
        error => Ok(page(
            None,
            &error.to_string(),
            false,
            StatusCode::from_u16(error.http_status()).unwrap_or(StatusCode::NOT_FOUND),
        )),
    }
}

/// `GET unsubscribe/{token}`: the confirmation page (never unsubscribes).
pub async fn unsubscribe_show(Params(token): Params<String>) -> laravel::Result<Response> {
    if !valid_token(&token) {
        return Err(laravel::abort(StatusCode::NOT_FOUND));
    }
    let claim = match crate::mail::read_token(&token) {
        Ok(claim) => claim,
        Err(error) => return error_page(error),
    };
    let recipient = crate::host::HostModels::current()
        .await
        .load_live(&claim.recipient)
        .await
        .map_err(laravel::Error::from)?;
    let kind = TypeRegistry::current().await.get(&claim.kind);
    match (recipient, kind) {
        (Some(recipient), Some(kind)) => {
            let message = in_locale(&recipient, || line("unsubscribe.confirm", &[("type", &kind.label())]));
            Ok(page(Some(&recipient), &message, true, StatusCode::OK))
        }
        (recipient, _) => Ok(page(
            recipient.as_ref(),
            &line("unsubscribe.gone", &[]),
            false,
            StatusCode::OK,
        )),
    }
}

/// `POST unsubscribe/{token}`: redeems the link (the one-click target).
pub async fn unsubscribe_store(Params(token): Params<String>) -> laravel::Result<Response> {
    if !valid_token(&token) {
        return Err(laravel::abort(StatusCode::NOT_FOUND));
    }
    let api = crate::notifications().await?;
    let result = match api.unsubscribe(&token).await {
        Ok(result) => result,
        Err(error) => return error_page(error),
    };
    let key = match result.outcome {
        UnsubscribeOutcome::Unsubscribed => "unsubscribe.done",
        UnsubscribeOutcome::AlreadyUnsubscribed => "unsubscribe.already",
        UnsubscribeOutcome::Required => "unsubscribe.required",
        UnsubscribeOutcome::Gone => "unsubscribe.gone",
    };
    let label = TypeRegistry::current()
        .await
        .get(&result.kind)
        .map_or_else(|| result.kind.clone(), |kind| kind.label());
    let recipient = match &result.recipient {
        Some(recipient) => crate::host::HostModels::current()
            .await
            .load(recipient)
            .await
            .map_err(laravel::Error::from)?,
        None => None,
    };
    let message = match &recipient {
        Some(recipient) => in_locale(recipient, || line(key, &[("type", &label)])),
        None => line(key, &[("type", &label)]),
    };
    Ok(page(recipient.as_ref(), &message, false, StatusCode::OK))
}
