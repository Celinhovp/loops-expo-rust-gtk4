//! Loops feed API access and response normalization.

use crate::{Account, Session, Video};
use reqwest::blocking::Client;
use serde_json::Value;
use std::sync::OnceLock;
use std::time::Duration;
use url::Url;

fn http_client() -> &'static Client {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        Client::builder()
            .timeout(Duration::from_secs(30))
            .pool_max_idle_per_host(4)
            .user_agent("Mozilla/5.0 (X11; Linux x86_64) LoopsDesktop/1.0")
            .build()
            .expect("http client")
    })
}

fn media_client() -> &'static Client {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        Client::builder()
            .timeout(Duration::from_secs(90))
            .pool_max_idle_per_host(4)
            .user_agent("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 LoopsDesktop/1.0")
            .build()
            .expect("media client")
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedScope {
    Following,
    Local,
    ForYou,
}

#[derive(Debug, Clone)]
pub struct FeedPage {
    pub videos: Vec<Video>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct SearchResults {
    pub accounts: Vec<Account>,
    pub videos: Vec<Video>,
    pub hashtags: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ProfileData {
    pub account: Account,
    pub videos: Vec<Video>,
    pub liked_videos: Vec<Video>,
    pub saved_videos: Vec<Video>,
    pub videos_cursor: Option<String>,
    pub liked_cursor: Option<String>,
    pub saved_cursor: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ExploreData {
    pub accounts: Vec<Account>,
    pub tags: Vec<(String, u64)>,
}

#[derive(Debug, Clone, Default)]
pub struct DirectConversation {
    pub id: String,
    pub title: String,
    pub preview: String,
    pub account_id: String,
}

#[derive(Debug, Clone, Default)]
pub struct DirectMessage {
    pub id: String,
    pub body: String,
}

#[derive(Debug, Clone, Default)]
pub struct AnalyticsSeries {
    pub metric: String,
    pub total: String,
    pub labels: Vec<String>,
    pub values: Vec<f64>,
}

#[derive(Debug, Clone, Default)]
pub struct Playlist {
    pub id: String,
    pub name: String,
    pub videos_count: u64,
}

pub fn fetch_playlists(session: &Session) -> Result<Vec<Playlist>, String> {
    let client = Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?;
    let response = client
        .get(format!(
            "https://{}/api/v1/studio/playlists?limit=50",
            session.instance
        ))
        .bearer_auth(&session.access_token)
        .send()
        .map_err(|e| e.to_string())?;
    let status = response.status();
    let body = response.text().map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(api_error(status, &body));
    }
    let payload: Value =
        serde_json::from_str(&body).map_err(|_| "Resposta de playlists inválida.".to_owned())?;
    let data = payload
        .get("data")
        .or_else(|| payload.get("playlists"))
        .or_else(|| payload.get("items"))
        .unwrap_or(&payload);
    Ok(data
        .as_array()
        .into_iter()
        .flatten()
        .map(|item| Playlist {
            id: item
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            name: item
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("Playlist")
                .to_owned(),
            videos_count: item
                .get("videos_count")
                .and_then(Value::as_u64)
                .unwrap_or_default(),
        })
        .collect())
}

pub fn create_playlist(session: &Session, name: &str, description: &str) -> Result<(), String> {
    let response = Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?
        .post(format!(
            "https://{}/api/v1/studio/playlists",
            session.instance
        ))
        .bearer_auth(&session.access_token)
        .json(&serde_json::json!({"name":name,"description":description}))
        .send()
        .map_err(|e| e.to_string())?;
    if response.status().is_success() {
        Ok(())
    } else {
        let status = response.status();
        let body = response.text().unwrap_or_default();
        Err(api_error(status, &body))
    }
}

pub fn delete_playlist(session: &Session, id: &str) -> Result<(), String> {
    let response = Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?
        .delete(format!(
            "https://{}/api/v1/studio/playlists/{id}",
            session.instance
        ))
        .bearer_auth(&session.access_token)
        .send()
        .map_err(|e| e.to_string())?;
    if response.status().is_success() {
        Ok(())
    } else {
        let status = response.status();
        let body = response.text().unwrap_or_default();
        Err(api_error(status, &body))
    }
}

pub fn fetch_playlist_videos(session: &Session, id: &str) -> Result<Vec<Video>, String> {
    let response = Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?
        .get(format!(
            "https://{}/api/v1/playlists/{id}/videos",
            session.instance
        ))
        .bearer_auth(&session.access_token)
        .send()
        .map_err(|e| e.to_string())?;
    let status = response.status();
    let body = response.text().map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(api_error(status, &body));
    }
    let payload: Value =
        serde_json::from_str(&body).map_err(|_| "Resposta da playlist inválida.".to_owned())?;
    Ok(normalize_video_list(&session.instance, &payload))
}

pub fn fetch_profile_links(session: &Session) -> Result<Vec<(String, String)>, String> {
    let response = Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?
        .get(format!(
            "https://{}/api/v1/account/settings/links",
            session.instance
        ))
        .bearer_auth(&session.access_token)
        .send()
        .map_err(|e| e.to_string())?;
    let status = response.status();
    let body = response.text().map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(api_error(status, &body));
    }
    let payload: Value =
        serde_json::from_str(&body).map_err(|_| "Resposta de links inválida.".to_owned())?;
    let data = payload.get("data").unwrap_or(&payload);
    let data = data.get("links").unwrap_or(data);
    Ok(data
        .as_array()
        .into_iter()
        .flatten()
        .map(|item| {
            (
                item.get("id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                item.get("url")
                    .or_else(|| item.get("link"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            )
        })
        .collect())
}

pub fn add_profile_link(session: &Session, url: &str) -> Result<(), String> {
    if !url.starts_with("https://") {
        return Err("O link precisa começar com https://".to_owned());
    }
    let response = Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?
        .post(format!(
            "https://{}/api/v1/account/settings/links/add",
            session.instance
        ))
        .bearer_auth(&session.access_token)
        .json(&serde_json::json!({"url":url}))
        .send()
        .map_err(|e| e.to_string())?;
    if response.status().is_success() {
        Ok(())
    } else {
        let status = response.status();
        let body = response.text().unwrap_or_default();
        Err(api_error(status, &body))
    }
}

pub fn delete_profile_link(session: &Session, id: &str) -> Result<(), String> {
    let response = Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?
        .post(format!(
            "https://{}/api/v1/account/settings/links/delete/{id}",
            session.instance
        ))
        .bearer_auth(&session.access_token)
        .send()
        .map_err(|e| e.to_string())?;
    if response.status().is_success() {
        Ok(())
    } else {
        let status = response.status();
        let body = response.text().unwrap_or_default();
        Err(api_error(status, &body))
    }
}

pub fn upload_profile_image(
    session: &Session,
    path: &std::path::Path,
    field: &str,
) -> Result<(), String> {
    if !["avatar", "header"].contains(&field) {
        return Err("Tipo de imagem de perfil inválido.".to_owned());
    }
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("image.jpg")
        .to_owned();
    let mime = match path
        .extension()
        .and_then(|x| x.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => "image/png",
        "webp" => "image/webp",
        "gif" => "image/gif",
        _ => "image/jpeg",
    };
    let part = reqwest::blocking::multipart::Part::file(path)
        .map_err(|e| e.to_string())?
        .file_name(name)
        .mime_str(mime)
        .map_err(|e| e.to_string())?;
    let form = reqwest::blocking::multipart::Form::new().part(field.to_owned(), part);
    let response = Client::builder()
        .timeout(Duration::from_secs(120))
        .build()
        .map_err(|e| e.to_string())?
        .post(format!(
            "https://{}/api/v1/account/settings/update-avatar",
            session.instance
        ))
        .bearer_auth(&session.access_token)
        .header("Accept", "application/json")
        .multipart(form)
        .send()
        .map_err(|e| format!("Falha ao enviar imagem: {e}"))?;
    if response.status().is_success() {
        Ok(())
    } else {
        let status = response.status();
        let body = response.text().unwrap_or_default();
        Err(api_error(status, &body))
    }
}

pub fn fetch_analytics(
    session: &Session,
    metric: &str,
    days: u32,
) -> Result<AnalyticsSeries, String> {
    let allowed = ["views", "likes", "comments", "shares", "followers", "links"];
    if !allowed.contains(&metric) {
        return Err("Métrica inválida.".to_owned());
    }
    let client = Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?;
    let mut url = Url::parse(&format!(
        "https://{}/api/v1/studio/analytics/{metric}",
        session.instance
    ))
    .map_err(|e| e.to_string())?;
    if metric != "links" {
        url.query_pairs_mut()
            .append_pair("range", &days.to_string());
    }
    let fetch = |url: Url| -> Result<Value, String> {
        let response = client
            .get(url)
            .bearer_auth(&session.access_token)
            .send()
            .map_err(|e| e.to_string())?;
        let status = response.status();
        let body = response.text().map_err(|e| e.to_string())?;
        if !status.is_success() {
            return Err(api_error(status, &body));
        }
        serde_json::from_str(&body).map_err(|_| "Resposta de métricas inválida.".to_owned())
    };
    let payload = fetch(url)?;
    let mut summary_url = Url::parse(&format!(
        "https://{}/api/v1/studio/analytics/summary",
        session.instance
    ))
    .map_err(|e| e.to_string())?;
    summary_url.set_query(None);
    let summary = fetch(summary_url)?;
    let data = payload
        .get("data")
        .or_else(|| payload.get("analytics"))
        .or_else(|| payload.get("items"))
        .unwrap_or(&payload);
    let points = data.as_array().cloned().unwrap_or_default();
    let summary_data = summary.get("data").unwrap_or(&summary);
    let total = payload
        .get("total")
        .or_else(|| summary_data.get(metric))
        .or_else(|| summary_data.get(format!("total_{metric}").as_str()))
        .map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| value.to_string())
        })
        .unwrap_or_else(|| "0".to_owned());
    let mut labels = Vec::new();
    let mut values = Vec::new();
    for point in points {
        if let Some(object) = point.as_object() {
            labels.push(
                object
                    .get("date")
                    .or_else(|| object.get("label"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            );
            let value = object
                .get(metric)
                .or_else(|| object.get("value"))
                .or_else(|| object.get("count"));
            values.push(
                value
                    .and_then(|value| {
                        value
                            .as_f64()
                            .or_else(|| value.as_str().and_then(|value| value.parse().ok()))
                    })
                    .unwrap_or_default(),
            );
        }
    }
    Ok(AnalyticsSeries {
        metric: metric.to_owned(),
        total,
        labels,
        values,
    })
}

fn dm_items(
    session: &Session,
    response: reqwest::blocking::Response,
) -> Result<Vec<Value>, String> {
    let status = response.status();
    let body = response.text().map_err(|error| error.to_string())?;
    if !status.is_success() {
        return Err(api_error(status, &body));
    }
    let payload: Value =
        serde_json::from_str(&body).map_err(|_| "Resposta de mensagens inválida.".to_owned())?;
    let data = payload
        .get("data")
        .or_else(|| payload.get("accounts"))
        .or_else(|| payload.get("items"))
        .or_else(|| payload.get("conversations"))
        .unwrap_or(&payload);
    let _ = session;
    Ok(data.as_array().cloned().unwrap_or_default())
}

pub fn search_dm_contacts(session: &Session, query: &str) -> Result<Vec<Account>, String> {
    let client = Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?;
    let response = client
        .post(format!("https://{}/api/v1/dm/search", session.instance))
        .bearer_auth(&session.access_token)
        .json(&serde_json::json!({"q": query}))
        .send()
        .map_err(|error| format!("Falha ao buscar pessoas: {error}"))?;
    Ok(dm_items(session, response)?
        .iter()
        .map(|item| normalize_account(&session.instance, item))
        .collect())
}

pub fn fetch_dm_conversations(
    session: &Session,
    filter: &str,
) -> Result<Vec<DirectConversation>, String> {
    let client = Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?;
    let mut url = Url::parse(&format!(
        "https://{}/api/v1/dm/conversations",
        session.instance
    ))
    .map_err(|e| e.to_string())?;
    url.query_pairs_mut().append_pair("filter", filter);
    dm_items(
        session,
        client
            .get(url)
            .bearer_auth(&session.access_token)
            .send()
            .map_err(|error| format!("Falha ao carregar conversas: {error}"))?,
    )?
    .iter()
    .map(|item| {
        let participants = item.get("participants").and_then(Value::as_array);
        let participant = item
            .get("participant")
            .or_else(|| item.get("account"))
            .or_else(|| participants.and_then(|items| items.first()));
        let account = participant.map(|value| normalize_account(&session.instance, value));
        let last = item.get("last_message").or_else(|| item.get("lastMessage"));
        Ok(DirectConversation {
            id: item
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            title: account
                .as_ref()
                .map(|a| {
                    if a.display_name.is_empty() {
                        a.username.clone()
                    } else {
                        a.display_name.clone()
                    }
                })
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| "Conversa".to_owned()),
            preview: last
                .and_then(|value| value.get("body"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            account_id: account.map(|a| a.id).unwrap_or_default(),
        })
    })
    .collect()
}

pub fn dm_conversation_action(
    session: &Session,
    conversation_id: &str,
    action: &str,
) -> Result<(), String> {
    let allowed = ["accept", "decline", "hide", "unhide"];
    if !allowed.contains(&action) {
        return Err("Ação de conversa inválida.".to_owned());
    }
    let client = Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?;
    let response = client
        .post(format!(
            "https://{}/api/v1/dm/conversations/{conversation_id}/{action}",
            session.instance
        ))
        .bearer_auth(&session.access_token)
        .send()
        .map_err(|error| error.to_string())?;
    if response.status().is_success() {
        Ok(())
    } else {
        let status = response.status();
        let body = response.text().unwrap_or_default();
        Err(api_error(status, &body))
    }
}

pub fn dm_lookup(session: &Session, account_id: &str) -> Result<DirectConversation, String> {
    let client = Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?;
    let response = client
        .post(format!(
            "https://{}/api/v1/dm/conversations/lookup",
            session.instance
        ))
        .bearer_auth(&session.access_token)
        .json(&serde_json::json!({"participant_id": account_id}))
        .send()
        .map_err(|error| error.to_string())?;
    let status = response.status();
    let body = response.text().map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(api_error(status, &body));
    }
    let payload: Value =
        serde_json::from_str(&body).map_err(|_| "Resposta de conversa inválida.".to_owned())?;
    let item = payload.get("data").unwrap_or(&payload);
    Ok(DirectConversation {
        id: item
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        title: item
            .get("participant")
            .and_then(|p| p.get("display_name").or_else(|| p.get("username")))
            .and_then(Value::as_str)
            .unwrap_or("Chat")
            .to_owned(),
        preview: String::new(),
        account_id: account_id.to_owned(),
    })
}

pub fn fetch_dm_messages(
    session: &Session,
    conversation_id: &str,
) -> Result<Vec<DirectMessage>, String> {
    let client = Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?;
    let response = client
        .get(format!(
            "https://{}/api/v1/dm/conversations/{conversation_id}/messages",
            session.instance
        ))
        .bearer_auth(&session.access_token)
        .send()
        .map_err(|e| e.to_string())?;
    Ok(dm_items(session, response)?
        .iter()
        .map(|item| DirectMessage {
            id: item
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            body: item
                .get("body")
                .and_then(Value::as_str)
                .unwrap_or("Mídia / Vídeo")
                .to_owned(),
        })
        .collect())
}

pub fn send_dm_message(session: &Session, conversation_id: &str, body: &str) -> Result<(), String> {
    let client = Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?;
    let response = client
        .post(format!("https://{}/api/v1/dm/messages", session.instance))
        .bearer_auth(&session.access_token)
        .json(&serde_json::json!({"type":"text", "body":body, "conversation_id":conversation_id}))
        .send()
        .map_err(|error| format!("Falha ao enviar mensagem: {error}"))?;
    if response.status().is_success() {
        Ok(())
    } else {
        let status = response.status();
        let body = response.text().unwrap_or_default();
        Err(api_error(status, &body))
    }
}

pub fn upload_video(
    session: &Session,
    path: &std::path::Path,
    caption: &str,
) -> Result<(), String> {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("video.mp4")
        .to_owned();
    let mime = match path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        _ => "video/mp4",
    };
    let part = reqwest::blocking::multipart::Part::file(path)
        .map_err(|error| format!("Não foi possível abrir o vídeo: {error}"))?
        .file_name(file_name)
        .mime_str(mime)
        .map_err(|error| error.to_string())?;
    let form = reqwest::blocking::multipart::Form::new()
        .text("caption", caption.to_owned())
        .text("visibility", "public")
        .text("is_local", "1")
        .text("is_sensitive", "0")
        .part("video", part);
    let client = Client::builder()
        .timeout(Duration::from_secs(180))
        .user_agent("LoopsDesktop/1.0")
        .build()
        .map_err(|error| error.to_string())?;
    let response = client
        .post(format!("https://{}/api/v1/studio/upload", session.instance))
        .bearer_auth(&session.access_token)
        .multipart(form)
        .send()
        .map_err(|error| format!("Falha ao enviar vídeo: {error}"))?;
    if response.status().is_success() {
        Ok(())
    } else {
        let status = response.status();
        let body = response.text().unwrap_or_default();
        Err(api_error(status, &body))
    }
}

pub fn fetch_privacy(session: &Session) -> Result<Value, String> {
    let client = Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?;
    let response = client
        .get(format!(
            "https://{}/api/v1/account/settings/privacy",
            session.instance
        ))
        .bearer_auth(&session.access_token)
        .send()
        .map_err(|e| e.to_string())?;
    let status = response.status();
    let body = response.text().map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(api_error(status, &body));
    }
    let payload: Value =
        serde_json::from_str(&body).map_err(|_| "Resposta de privacidade inválida.".to_owned())?;
    Ok(payload.get("data").cloned().unwrap_or(payload))
}

pub fn save_privacy_value(session: &Session, key: &str, value: bool) -> Result<(), String> {
    let allowed = [
        "discoverable",
        "private_account",
        "private",
        "allow_comments",
        "comments_enabled",
        "allow_messages",
    ];
    if !allowed.contains(&key) {
        return Err("Preferência de privacidade inválida.".to_owned());
    }
    let client = Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?;
    let response = client
        .post(format!(
            "https://{}/api/v1/account/settings/privacy",
            session.instance
        ))
        .bearer_auth(&session.access_token)
        .json(&serde_json::json!({key:value}))
        .send()
        .map_err(|e| e.to_string())?;
    if response.status().is_success() {
        Ok(())
    } else {
        let status = response.status();
        let body = response.text().unwrap_or_default();
        Err(api_error(status, &body))
    }
}

#[derive(Debug, Clone, Default)]
pub struct PrivacyDetails {
    pub settings: Value,
    pub direct_messages: Value,
    pub blocked: Vec<Account>,
}

pub fn fetch_privacy_details(session: &Session) -> Result<PrivacyDetails, String> {
    let settings = fetch_privacy(session)?;
    let client = Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?;
    let get = |path: &str| -> Result<Value, String> {
        let response = client
            .get(format!("https://{}{}", session.instance, path))
            .bearer_auth(&session.access_token)
            .send()
            .map_err(|e| e.to_string())?;
        let status = response.status();
        let body = response.text().map_err(|e| e.to_string())?;
        if !status.is_success() {
            return Err(api_error(status, &body));
        }
        let value: Value = serde_json::from_str(&body)
            .map_err(|_| "Resposta de privacidade inválida.".to_owned())?;
        Ok(value.get("data").cloned().unwrap_or(value))
    };
    let direct_messages = get("/api/v1/account/settings/dm/status")?;
    let payload = get("/api/v1/account/settings/blocked-accounts")?;
    let data = payload
        .get("accounts")
        .or_else(|| payload.get("items"))
        .unwrap_or(&payload);
    let blocked = data
        .as_array()
        .into_iter()
        .flatten()
        .map(|item| normalize_account(&session.instance, item.get("account").unwrap_or(item)))
        .collect();
    Ok(PrivacyDetails {
        settings,
        direct_messages,
        blocked,
    })
}

pub fn update_dm_policy(session: &Session, state: &str) -> Result<(), String> {
    if state.trim().is_empty() {
        return Err("Estado de mensagens inválido.".to_owned());
    }
    let response = Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?
        .post(format!(
            "https://{}/api/v1/account/settings/dm/update",
            session.instance
        ))
        .bearer_auth(&session.access_token)
        .json(&serde_json::json!({"state":state}))
        .send()
        .map_err(|e| e.to_string())?;
    if response.status().is_success() {
        Ok(())
    } else {
        let status = response.status();
        let body = response.text().unwrap_or_default();
        Err(api_error(status, &body))
    }
}

pub fn unblock_account(session: &Session, id: &str) -> Result<(), String> {
    let response = Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?
        .post(format!(
            "https://{}/api/v1/account/unblock/{id}",
            session.instance
        ))
        .bearer_auth(&session.access_token)
        .send()
        .map_err(|e| e.to_string())?;
    if response.status().is_success() {
        Ok(())
    } else {
        let status = response.status();
        let body = response.text().unwrap_or_default();
        Err(api_error(status, &body))
    }
}

pub fn update_profile(session: &Session, name: &str, bio: &str) -> Result<Account, String> {
    let client = Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?;
    let response = client
        .post(format!(
            "https://{}/api/v1/account/settings/bio",
            session.instance
        ))
        .bearer_auth(&session.access_token)
        .json(&serde_json::json!({"name":name,"bio":bio}))
        .send()
        .map_err(|e| format!("Falha ao salvar perfil: {e}"))?;
    let status = response.status();
    let body = response.text().map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(api_error(status, &body));
    }
    let payload: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let value = payload.get("data").unwrap_or(&payload);
    Ok(normalize_account(&session.instance, value))
}

pub fn fetch_explore_data(session: &Session) -> Result<ExploreData, String> {
    let client = Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|error| error.to_string())?;
    let get = |path: &str| -> Result<Value, String> {
        let response = client
            .get(format!("https://{}{}", session.instance, path))
            .bearer_auth(&session.access_token)
            .send()
            .map_err(|error| format!("Falha ao carregar Explorar: {error}"))?;
        let status = response.status();
        let body = response.text().map_err(|error| error.to_string())?;
        if !status.is_success() {
            return Err(api_error(status, &body));
        }
        serde_json::from_str(&body).map_err(|_| "Resposta de Explorar inválida.".to_owned())
    };
    let accounts_payload = get("/api/v1/accounts/suggested")?;
    let accounts = accounts_payload
        .get("data")
        .unwrap_or(&accounts_payload)
        .as_array()
        .into_iter()
        .flatten()
        .map(|item| normalize_account(&session.instance, item))
        .collect();
    let tags_payload = get("/api/v1/explore/tags")?;
    let tags = tags_payload
        .get("data")
        .unwrap_or(&tags_payload)
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let name = item
                .get("name")
                .or_else(|| item.get("slug"))?
                .as_str()?
                .to_owned();
            let count = item
                .get("count")
                .and_then(Value::as_u64)
                .unwrap_or_default();
            Some((name, count))
        })
        .collect();
    Ok(ExploreData { accounts, tags })
}

pub fn fetch_relations(session: &Session, suggestions: bool) -> Result<Vec<Account>, String> {
    if suggestions {
        let client = Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| e.to_string())?;
        let response = client
            .get(format!("https://{}/api/v1/accounts/suggested", session.instance))
            .bearer_auth(&session.access_token)
            .send()
            .map_err(|error| format!("Falha ao carregar sugestões: {error}"))?;
        let status = response.status();
        let body = response.text().map_err(|error| error.to_string())?;
        if !status.is_success() {
            return Err(api_error(status, &body));
        }
        let payload: Value =
            serde_json::from_str(&body).map_err(|_| "Resposta de contas inválida.".to_owned())?;
        let data = payload
            .get("data")
            .or_else(|| payload.get("accounts"))
            .unwrap_or(&payload);
        return Ok(data
            .as_array()
            .into_iter()
            .flatten()
            .map(|item| normalize_account(&session.instance, item))
            .collect());
    }

    // Para "Seguindo":
    // 1. Obter o account_id próprio caso não tenha ou seja "self"
    let mut account_id = session
        .account
        .as_ref()
        .map(|account| account.id.as_str())
        .filter(|id| !id.is_empty() && *id != "self")
        .unwrap_or("")
        .to_owned();

    if account_id.is_empty() {
        if let Ok(profile) = fetch_profile(session, None) {
            if !profile.account.id.is_empty() {
                account_id = profile.account.id;
            }
        }
    }

    let client = Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|error| error.to_string())?;

    let try_paths = if !account_id.is_empty() && account_id != "self" {
        vec![
            format!("/api/v1/account/following/{account_id}"),
            format!("/api/v1/accounts/{account_id}/following"),
            "/api/v1/feed/following".to_owned(),
        ]
    } else {
        vec![
            "/api/v1/account/following".to_owned(),
            "/api/v1/feed/following".to_owned(),
            "/api/v1/accounts/suggested".to_owned(),
        ]
    };

    let mut last_error = String::new();
    for path in try_paths {
        if let Ok(response) = client
            .get(format!("https://{}{}", session.instance, path))
            .bearer_auth(&session.access_token)
            .send()
        {
            let status = response.status();
            if status.is_success() {
                if let Ok(body) = response.text() {
                    if let Ok(payload) = serde_json::from_str::<Value>(&body) {
                        let data = payload
                            .get("data")
                            .or_else(|| payload.get("accounts"))
                            .or_else(|| payload.get("items"))
                            .unwrap_or(&payload);
                        if let Some(arr) = data.as_array() {
                            return Ok(arr
                                .iter()
                                .map(|item| normalize_account(&session.instance, item))
                                .collect());
                        }
                    }
                }
            } else {
                last_error = format!("HTTP {status}");
            }
        }
    }
    Err(if last_error.is_empty() {
        "Não foi possível carregar as contas que você segue.".to_owned()
    } else {
        last_error
    })
}

pub fn fetch_tag_feed(
    session: &Session,
    tag: Option<&str>,
    cursor: Option<&str>,
) -> Result<FeedPage, String> {
    let client = Client::builder()
        .timeout(Duration::from_secs(35))
        .build()
        .map_err(|error| error.to_string())?;

    if let Some(t) = tag.filter(|t| !t.trim().is_empty()) {
        let clean_tag = t.trim().trim_start_matches('#');
        let encoded: String = url::form_urlencoded::byte_serialize(clean_tag.as_bytes()).collect();
        let mut candidates = vec![
            format!("https://{}/api/v1/explore/tag-feed/{encoded}", session.instance),
            format!("https://{}/api/v1/explore/tag/{encoded}", session.instance),
            format!("https://{}/api/v1/timelines/tag/{encoded}", session.instance),
        ];
        if cursor.is_none() {
            candidates.push(format!(
                "https://{}/api/v1/search?query={encoded}&type=videos&limit=24",
                session.instance
            ));
            candidates.push(format!(
                "https://{}/api/v1/search?query={encoded}&type=all&limit=24",
                session.instance
            ));
        }
        for mut url_str in candidates {
            if let Some(c) = cursor.filter(|c| !c.is_empty()) {
                let enc_c: String = url::form_urlencoded::byte_serialize(c.as_bytes()).collect();
                let sep = if url_str.contains('?') { '&' } else { '?' };
                url_str.push_str(&format!("{sep}cursor={enc_c}"));
            }
            if let Ok(url) = Url::parse(&url_str) {
                if let Ok(response) = client
                    .get(url)
                    .bearer_auth(&session.access_token)
                    .send()
                {
                    if response.status().is_success() {
                        if let Ok(body) = response.text() {
                            if let Ok(payload) = serde_json::from_str::<Value>(&body) {
                                let videos = if url_str.contains("/api/v1/search") {
                                    payload
                                        .get("data")
                                        .and_then(|d| d.get("videos").or_else(|| d.get("posts")))
                                        .or_else(|| payload.get("videos"))
                                        .or_else(|| payload.get("posts"))
                                        .and_then(Value::as_array)
                                        .map(|arr| {
                                            arr.iter()
                                                .map(|item| normalize_video(&session.instance, item))
                                                .filter(|v| !v.id.is_empty() && (v.video_url.is_some() || v.thumbnail.is_some()))
                                                .collect::<Vec<_>>()
                                        })
                                        .unwrap_or_else(|| normalize_video_list(&session.instance, &payload))
                                } else {
                                    normalize_video_list(&session.instance, &payload)
                                };
                                if !videos.is_empty() {
                                    let next_cursor = payload
                                        .get("meta")
                                        .and_then(|meta| meta.get("next_cursor"))
                                        .and_then(Value::as_str)
                                        .map(str::to_owned);
                                    return Ok(FeedPage {
                                        videos,
                                        next_cursor,
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }
        return Ok(FeedPage {
            videos: Vec::new(),
            next_cursor: None,
        });
    }

    // Fallback: /api/v1/feed/for-you (vídeos populares / recomendados)
    let mut url = Url::parse(&format!("https://{}/api/v1/feed/for-you", session.instance))
        .map_err(|_| "Endereço do servidor inválido.".to_owned())?;
    if let Some(cursor) = cursor.filter(|cursor| !cursor.is_empty()) {
        url.query_pairs_mut().append_pair("cursor", cursor);
    }
    let response = client
        .get(url)
        .bearer_auth(&session.access_token)
        .send()
        .map_err(|error| format!("Falha ao carregar vídeos em alta: {error}"))?;
    let status = response.status();
    let body = response.text().map_err(|error| error.to_string())?;
    if !status.is_success() {
        return Err(api_error(status, &body));
    }
    let payload: Value =
        serde_json::from_str(&body).map_err(|_| "Resposta de vídeos inválida.".to_owned())?;
    let next_cursor = payload
        .get("meta")
        .and_then(|meta| meta.get("next_cursor"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let videos = normalize_video_list(&session.instance, &payload);
    Ok(FeedPage {
        videos,
        next_cursor,
    })
}

pub fn fetch_own_profile(session: &Session) -> Result<ProfileData, String> {
    fetch_profile(session, None)
}

pub fn fetch_profile(session: &Session, account_id: Option<&str>) -> Result<ProfileData, String> {
    let client = Client::builder()
        .timeout(Duration::from_secs(35))
        .build()
        .map_err(|error| error.to_string())?;
    let get_json = |path: &str| -> Result<Value, String> {
        let response = client
            .get(format!("https://{}{}", session.instance, path))
            .bearer_auth(&session.access_token)
            .send()
            .map_err(|error| format!("Falha ao carregar perfil: {error}"))?;
        let status = response.status();
        let body = response.text().map_err(|error| error.to_string())?;
        if !status.is_success() {
            return Err(api_error(status, &body));
        }
        serde_json::from_str(&body).map_err(|_| "Resposta de perfil inválida.".to_owned())
    };
    let account_route = account_id
        .filter(|id| !id.is_empty())
        .map(|id| format!("/api/v1/account/info/{id}"))
        .unwrap_or_else(|| "/api/v1/account/info/self".to_owned());
    let account_payload = get_json(&account_route)?;
    let account_value = account_payload.get("data").unwrap_or(&account_payload);
    let mut account = normalize_account(&session.instance, account_value);
    let videos_route = account_id
        .filter(|id| !id.is_empty())
        .map(|id| format!("/api/v1/feed/account/{id}"))
        .unwrap_or_else(|| "/api/v1/feed/account/self".to_owned());
    let videos_payload = get_json(&videos_route)?;
    let videos = normalize_video_list(&session.instance, &videos_payload);
    let videos_cursor = payload_next_cursor(&videos_payload);
    let meta_total = videos_payload
        .get("meta")
        .and_then(|m| {
            m.get("total")
                .or_else(|| m.get("count"))
                .or_else(|| m.get("total_count"))
        })
        .or_else(|| videos_payload.get("total"))
        .and_then(|v| v.as_u64().or_else(|| v.as_i64().map(|n| n.max(0) as u64)))
        .unwrap_or(0);
    if account.videos_count == 0 || account.videos_count < videos.len() as u64 {
        account.videos_count = meta_total.max(videos.len() as u64);
    }
    let liked_payload = if account_id.is_none() {
        get_json("/api/v1/account/videos/likes").ok()
    } else {
        None
    };
    let liked_videos = liked_payload
        .as_ref()
        .map(|payload| normalize_video_list(&session.instance, payload))
        .unwrap_or_default();
    let liked_cursor = liked_payload.as_ref().and_then(payload_next_cursor);
    let saved_payload = if account_id.is_none() {
        get_json("/api/v1/account/favourites").ok()
    } else {
        None
    };
    let saved_videos = saved_payload
        .as_ref()
        .map(|payload| normalize_video_list(&session.instance, payload))
        .unwrap_or_default();
    let saved_cursor = saved_payload.as_ref().and_then(payload_next_cursor);
    Ok(ProfileData {
        account,
        videos,
        liked_videos,
        saved_videos,
        videos_cursor,
        liked_cursor,
        saved_cursor,
    })
}

pub fn fetch_profile_video_page(
    session: &Session,
    account_id: Option<&str>,
    tab: &str,
    cursor: &str,
) -> Result<FeedPage, String> {
    let route = match tab {
        "liked" if account_id.is_none() => "/api/v1/account/videos/likes".to_owned(),
        "saved" if account_id.is_none() => "/api/v1/account/favourites".to_owned(),
        "videos" => account_id
            .filter(|id| !id.is_empty())
            .map(|id| format!("/api/v1/feed/account/{id}"))
            .unwrap_or_else(|| "/api/v1/feed/account/self".to_owned()),
        _ => return Err("Esta seção não está disponível para este perfil.".to_owned()),
    };
    let mut url = Url::parse(&format!("https://{}{}", session.instance, route))
        .map_err(|error| error.to_string())?;
    url.query_pairs_mut().append_pair("cursor", cursor);
    let response = Client::builder()
        .timeout(Duration::from_secs(35))
        .build()
        .map_err(|error| error.to_string())?
        .get(url)
        .bearer_auth(&session.access_token)
        .send()
        .map_err(|error| format!("Falha ao carregar mais vídeos do perfil: {error}"))?;
    let status = response.status();
    let body = response.text().map_err(|error| error.to_string())?;
    if !status.is_success() {
        return Err(api_error(status, &body));
    }
    let payload: Value =
        serde_json::from_str(&body).map_err(|_| "Resposta de perfil inválida.".to_owned())?;
    Ok(FeedPage {
        videos: normalize_video_list(&session.instance, &payload),
        next_cursor: payload_next_cursor(&payload),
    })
}

pub fn cache_image(url: &str, key: &str) -> Result<std::path::PathBuf, String> {
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return Err("Endereço de imagem inválido.".to_owned());
    }
    let cache_root = std::env::var_os("XDG_CACHE_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| std::path::PathBuf::from(home).join(".cache"))
        })
        .ok_or_else(|| "Diretório de cache indisponível.".to_owned())?
        .join("loops")
        .join("images");
    std::fs::create_dir_all(&cache_root).map_err(|error| error.to_string())?;

    let mut hasher_seed = 0u64;
    for b in url.bytes() {
        hasher_seed = hasher_seed.wrapping_mul(31).wrapping_add(b as u64);
    }
    let safe_key: String = key
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .take(64)
        .collect();

    // Checar se já existe com qualquer extensão (.jpg, .png, .gif, .webp, .image)
    for ext in &["jpg", "png", "webp", "gif", "image"] {
        let candidate = if safe_key.is_empty() {
            cache_root.join(format!("img_{hasher_seed:x}.{ext}"))
        } else {
            cache_root.join(format!("{safe_key}_{hasher_seed:x}.{ext}"))
        };
        if candidate.is_file() && std::fs::metadata(&candidate).map(|m| m.len()).unwrap_or(0) > 0 {
            return Ok(candidate);
        }
    }

    let response = media_client()
        .get(url)
        .header("Accept", "image/*,*/*;q=0.8")
        .send()
        .map_err(|error| format!("Falha ao baixar imagem: {error}"))?;
    if !response.status().is_success() {
        return Err(format!(
            "Falha ao baixar imagem (HTTP {}).",
            response.status()
        ));
    }
    let bytes = response.bytes().map_err(|error| error.to_string())?;
    if bytes.is_empty() || bytes.len() > 24 * 1024 * 1024 {
        return Err("A imagem está vazia ou excede 24 MB.".to_owned());
    }

    let ext = if bytes.starts_with(b"\x89PNG") {
        "png"
    } else if bytes.starts_with(b"GIF8") {
        "gif"
    } else if bytes.starts_with(b"RIFF") && bytes.len() > 12 && &bytes[8..12] == b"WEBP" {
        "webp"
    } else {
        "jpg"
    };

    let filename = if safe_key.is_empty() {
        format!("img_{hasher_seed:x}.{ext}")
    } else {
        format!("{safe_key}_{hasher_seed:x}.{ext}")
    };
    let destination = cache_root.join(filename);
    let temporary = destination.with_extension("tmp");
    std::fs::write(&temporary, &bytes).map_err(|error| error.to_string())?;
    std::fs::rename(&temporary, &destination).map_err(|error| error.to_string())?;
    Ok(destination)
}

pub fn cache_media(url: &str, key: &str) -> Result<std::path::PathBuf, String> {
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return Err("Endereço de mídia inválido.".to_owned());
    }
    let cache_root = std::env::var_os("XDG_CACHE_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| std::path::PathBuf::from(home).join(".cache"))
        })
        .ok_or_else(|| "Diretório de cache indisponível.".to_owned())?
        .join("loops")
        .join("media");
    std::fs::create_dir_all(&cache_root).map_err(|error| error.to_string())?;

    let mut hasher_seed = 0u64;
    for b in url.bytes() {
        hasher_seed = hasher_seed.wrapping_mul(31).wrapping_add(b as u64);
    }
    let safe_key: String = key
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .take(64)
        .collect();

    let url_lower = url.to_ascii_lowercase();
    let url_path = url_lower.split('?').next().unwrap_or("");
    let ext = if url_path.ends_with(".webm") {
        "webm"
    } else if url_path.ends_with(".mov") {
        "mov"
    } else if url_path.ends_with(".gif") {
        "gif"
    } else {
        "mp4"
    };

    let filename = if safe_key.is_empty() {
        format!("med_{hasher_seed:x}.{ext}")
    } else {
        format!("{safe_key}_{hasher_seed:x}.{ext}")
    };
    let destination = cache_root.join(filename);
    if destination.is_file() && std::fs::metadata(&destination).map(|m| m.len()).unwrap_or(0) > 1024 {
        return Ok(destination);
    }

    let response = media_client()
        .get(url)
        .send()
        .map_err(|error| format!("Falha ao baixar mídia: {error}"))?;

    if !response.status().is_success() {
        return Err(format!("Falha ao baixar mídia (HTTP {}).", response.status()));
    }
    let bytes = response.bytes().map_err(|error| error.to_string())?;
    if bytes.is_empty() {
        return Err("Arquivo de mídia vazio.".to_owned());
    }
    let temporary = destination.with_extension("tmp");
    std::fs::write(&temporary, &bytes).map_err(|error| error.to_string())?;
    std::fs::rename(&temporary, &destination).map_err(|error| error.to_string())?;
    Ok(destination)
}

pub fn cache_video_thumbnail(url: &str, video_id: &str) -> Result<std::path::PathBuf, String> {
    cache_image(url, video_id)
}

fn payload_next_cursor(payload: &Value) -> Option<String> {
    payload
        .get("meta")
        .and_then(|meta| meta.get("next_cursor"))
        .and_then(Value::as_str)
        .filter(|cursor| !cursor.is_empty())
        .map(str::to_owned)
}

fn normalize_video_list(instance: &str, payload: &Value) -> Vec<Video> {
    let mut data = payload
        .get("data")
        .or_else(|| payload.get("items"))
        .or_else(|| payload.get("videos"))
        .or_else(|| payload.get("posts"))
        .or_else(|| payload.get("statuses"))
        .unwrap_or(payload);
    if data.is_object() {
        data = data
            .get("videos")
            .or_else(|| data.get("posts"))
            .or_else(|| data.get("statuses"))
            .or_else(|| data.get("items"))
            .or_else(|| data.get("data"))
            .unwrap_or(data);
    }
    data.as_array()
        .into_iter()
        .flatten()
        .map(|item| normalize_video(instance, item))
        .filter(|video| !video.id.is_empty() && (video.video_url.is_some() || video.thumbnail.is_some()))
        .collect()
}

pub fn fetch_video_detail(session: &Session, video_id: &str) -> Result<Video, String> {
    let client = Client::builder()
        .timeout(Duration::from_secs(20))
        .user_agent("LoopsDesktop/1.0")
        .build()
        .map_err(|error| error.to_string())?;
    let encoded_id: String = url::form_urlencoded::byte_serialize(video_id.as_bytes()).collect();
    let response = client
        .get(format!("https://{}/api/v1/video/{encoded_id}", session.instance))
        .bearer_auth(&session.access_token)
        .send()
        .map_err(|error| format!("Falha ao carregar vídeo: {error}"))?;
    let status = response.status();
    let body = response.text().map_err(|error| error.to_string())?;
    if !status.is_success() {
        return Err(api_error(status, &body));
    }
    let payload: Value =
        serde_json::from_str(&body).map_err(|_| "Resposta do vídeo inválida.".to_owned())?;
    let value = payload.get("data").unwrap_or(&payload);
    Ok(normalize_video(&session.instance, value))
}

pub fn fetch_notifications(
    session: &Session,
    kind: &str,
) -> Result<Vec<crate::Notification>, String> {
    let client = Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|error| error.to_string())?;
    let mut url = Url::parse(&format!(
        "https://{}/api/v1/account/notifications",
        session.instance
    ))
    .map_err(|_| "Endereço do servidor inválido.".to_owned())?;
    if !kind.is_empty() {
        url.query_pairs_mut().append_pair("type", kind);
    }
    url.query_pairs_mut().append_pair("limit", "40");
    let response = client
        .get(url)
        .bearer_auth(&session.access_token)
        .send()
        .map_err(|error| format!("Falha ao carregar notificações: {error}"))?;
    let status = response.status();
    let body = response.text().map_err(|error| error.to_string())?;
    if !status.is_success() {
        return Err(api_error(status, &body));
    }
    let payload: Value =
        serde_json::from_str(&body).map_err(|_| "Resposta de notificações inválida.".to_owned())?;
    let rows = payload
        .get("data")
        .or_else(|| payload.get("notifications"))
        .or_else(|| payload.get("items"))
        .unwrap_or(&payload);
    Ok(rows
        .as_array()
        .into_iter()
        .flatten()
        .map(|row| {
            let account_value = row.get("actor").or_else(|| row.get("account")).or_else(|| row.get("user"));
            let account =
                account_value.map(|account| normalize_account(&session.instance, account));
            let actor = account
                .as_ref()
                .map(|account| {
                    if account.display_name.is_empty() {
                        account.username.as_str()
                    } else {
                        account.display_name.as_str()
                    }
                })
                .filter(|name| !name.is_empty())
                .unwrap_or("Alguém");
            let is_system = kind == "system" || row.get("type").and_then(Value::as_str).unwrap_or_default().starts_with("system");
            let action = if is_system {
                row.get("message")
                    .or_else(|| row.get("body"))
                    .or_else(|| row.get("content"))
                    .or_else(|| row.get("description"))
                    .or_else(|| row.get("title"))
                    .and_then(Value::as_str)
                    .unwrap_or("Aviso oficial do Loops.")
            } else {
                match row.get("type").and_then(Value::as_str).unwrap_or_default() {
                    "new_follower" | "follow" | "followers" => "começou a seguir você.",
                    "comment.like" | "commentReply.like" => "curtiu seu comentário.",
                    "favourite" | "like" | "videoLike" => "curtiu seu vídeo.",
                    "video.commentReply" | "commentReply" => "respondeu ao seu comentário.",
                    "comment" | "comments" => "comentou no seu vídeo.",
                    "mention" => "mencionou você.",
                    "reblog" => "compartilhou seu vídeo.",
                    other if !other.is_empty() => other,
                    _ => "interagiu com você.",
                }
            };
            let summary = if is_system {
                action.to_owned()
            } else {
                format!("{actor} {action}")
            };
            crate::Notification {
                id: row
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                kind: row
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                read: row.get("read_at").is_some_and(|value| !value.is_null()),
                summary,
                account,
                created_at: row
                    .get("created_at")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            }
        })
        .collect())
}

pub fn fetch_unread_notification_count(session: &Session) -> Result<u64, String> {
    let response = Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())?
        .get(format!(
            "https://{}/api/v1/account/notifications/count",
            session.instance
        ))
        .bearer_auth(&session.access_token)
        .send()
        .map_err(|e| e.to_string())?;
    let status = response.status();
    let body = response.text().map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(api_error(status, &body));
    }
    let payload: Value =
        serde_json::from_str(&body).map_err(|_| "Contagem de notificações inválida.".to_owned())?;
    Ok(payload
        .get("data")
        .and_then(|v| v.get("unread_count"))
        .or_else(|| payload.get("unread_count"))
        .and_then(Value::as_u64)
        .unwrap_or_default())
}

pub fn mark_notifications_read(session: &Session, kind: &str) -> Result<(), String> {
    let client = Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|error| error.to_string())?;
    let response = client
        .post(format!(
            "https://{}/api/v1/account/notifications/mark-all-read",
            session.instance
        ))
        .bearer_auth(&session.access_token)
        .json(&serde_json::json!({"type": kind}))
        .send()
        .map_err(|error| format!("Falha ao marcar notificações como lidas: {error}"))?;
    if response.status().is_success() {
        Ok(())
    } else {
        let status = response.status();
        let body = response.text().unwrap_or_default();
        Err(api_error(status, &body))
    }
}

/// Search accounts, videos/statuses, or hashtags using the Loops API.
pub fn search(session: &Session, query: &str, filter: &str) -> Result<SearchResults, String> {
    let client = Client::builder()
        .timeout(Duration::from_secs(30))
        .user_agent("LoopsDesktop/1.0")
        .build()
        .map_err(|error| error.to_string())?;
    let search_type = match filter {
        "users" | "accounts" => "users",
        "videos" | "statuses" => "videos",
        "hashtags" => "hashtags",
        _ => "all",
    };
    let mut url = Url::parse(&format!("https://{}/api/v1/search", session.instance))
        .map_err(|_| "Endereço do servidor inválido.".to_owned())?;
    url.query_pairs_mut()
        .append_pair("query", query)
        .append_pair("type", search_type)
        .append_pair("limit", "20");
    let response = client
        .get(url)
        .bearer_auth(&session.access_token)
        .send()
        .map_err(|error| format!("Falha na pesquisa: {error}"))?;
    let status = response.status();
    let body = response.text().map_err(|error| error.to_string())?;
    if !status.is_success() {
        return Err(api_error(status, &body));
    }
    let mut payload: Value =
        serde_json::from_str(&body).map_err(|_| "Resposta da pesquisa inválida.".to_owned())?;
    let top_data_array = payload.get("data").and_then(Value::as_array).cloned();
    if let Some(data) = payload.get_mut("data") {
        if data.is_object() {
            payload = data.clone();
        }
    }
    let accounts = payload
        .get("users")
        .or_else(|| payload.get("accounts"))
        .and_then(Value::as_array)
        .or_else(|| {
            if search_type == "users" {
                top_data_array.as_ref().or_else(|| payload.as_array())
            } else {
                None
            }
        })
        .into_iter()
        .flatten()
        .map(|item| normalize_account(&session.instance, item))
        .collect();
    let mut videos: Vec<Video> = payload
        .get("videos")
        .or_else(|| payload.get("posts"))
        .or_else(|| payload.get("statuses"))
        .or_else(|| payload.get("results"))
        .or_else(|| payload.get("items"))
        .and_then(Value::as_array)
        .or_else(|| {
            if search_type == "videos" {
                top_data_array.as_ref().or_else(|| payload.as_array())
            } else {
                None
            }
        })
        .into_iter()
        .flatten()
        .map(|item| normalize_video(&session.instance, item))
        .filter(|video| !video.id.is_empty() && (video.video_url.is_some() || video.thumbnail.is_some()))
        .collect();
    if search_type == "videos" && videos.is_empty() {
        if let Ok(all_res) = search(session, query, "all") {
            videos = all_res.videos;
        }
    }
    let hashtags = payload
        .get("hashtags")
        .or_else(|| payload.get("tags"))
        .and_then(Value::as_array)
        .or_else(|| {
            if search_type == "hashtags" {
                top_data_array.as_ref().or_else(|| payload.as_array())
            } else {
                None
            }
        })
        .into_iter()
        .flatten()
        .filter_map(|tag| {
            tag.as_str()
                .or_else(|| tag.get("name").and_then(Value::as_str))
                .or_else(|| tag.get("slug").and_then(Value::as_str))
        })
        .map(str::to_owned)
        .collect();
    Ok(SearchResults {
        accounts,
        videos,
        hashtags,
    })
}

fn api_error(status: reqwest::StatusCode, body: &str) -> String {
    let detail = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|value| {
            value
                .get("error_description")
                .or_else(|| value.get("error"))
                .or_else(|| value.get("message"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| body.chars().take(320).collect());
    if detail.is_empty() {
        format!("HTTP {status}")
    } else {
        format!("HTTP {status}: {detail}")
    }
}

fn resolve_url(instance: &str, value: Option<&Value>) -> Option<String> {
    let value = value?;
    let raw = if let Some(s) = value.as_str().filter(|s| !s.is_empty()) {
        s.to_string()
    } else if let Some(obj) = value.as_object() {
        if let Some(u) = obj.get("url").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            u.to_string()
        } else if let Some(u) = obj.get("src").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            u.to_string()
        } else {
            return None;
        }
    } else {
        return None;
    };
    if raw.starts_with("http://") || raw.starts_with("https://") {
        Some(raw)
    } else if raw.starts_with("//") {
        Some(format!("https:{raw}"))
    } else {
        let base = Url::parse(&format!("https://{instance}/")).ok()?;
        base.join(&raw).ok().map(|url| url.to_string())
    }
}

fn normalize_account(instance: &str, value: &Value) -> Account {
    let id_str = value
        .get("id")
        .or_else(|| value.get("pk"))
        .and_then(|v| {
            v.as_str()
                .map(str::to_owned)
                .or_else(|| v.as_u64().map(|n| n.to_string()))
                .or_else(|| v.as_i64().map(|n| n.to_string()))
        })
        .unwrap_or_default();

    Account {
        id: id_str,
        username: value
            .get("username")
            .or_else(|| value.get("acct"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        display_name: value
            .get("display_name")
            .or_else(|| value.get("name"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        avatar: resolve_url(
            instance,
            value
                .get("avatar")
                .or_else(|| value.get("avatar_static"))
                .or_else(|| value.get("avatar_url"))
                .or_else(|| value.get("profile_image_url"))
                .or_else(|| value.get("picture"))
                .or_else(|| value.get("icon"))
                .or_else(|| value.get("image")),
        ),
        bio: value
            .get("bio")
            .or_else(|| value.get("note"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        followers_count: value
            .get("followers_count")
            .or_else(|| value.get("follower_count"))
            .and_then(|v| v.as_u64().or_else(|| v.as_i64().map(|n| n.max(0) as u64)))
            .unwrap_or_default(),
        videos_count: value
            .get("videos_count")
            .or_else(|| value.get("video_count"))
            .or_else(|| value.get("loops_count"))
            .or_else(|| value.get("media_count"))
            .or_else(|| value.get("statuses_count"))
            .or_else(|| value.get("posts_count"))
            .and_then(|v| v.as_u64().or_else(|| v.as_i64().map(|n| n.max(0) as u64)))
            .unwrap_or_default(),
        likes_count: value
            .get("likes_count")
            .and_then(|v| v.as_u64().or_else(|| v.as_i64().map(|n| n.max(0) as u64)))
            .unwrap_or_default(),
        header: resolve_url(
            instance,
            value.get("header").or_else(|| value.get("banner")),
        ),
        website: value
            .get("website")
            .or_else(|| value.get("url"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        is_following: value
            .get("is_following")
            .or_else(|| value.get("following"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
    }
}

fn normalize_video(instance: &str, item: &Value) -> Video {
    let media = item.get("media").or_else(|| item.get("video"));
    let attachments = item.get("media_attachments").and_then(Value::as_array);
    let attachment = attachments.and_then(|items| {
        items.iter().find(|item| {
            matches!(
                item.get("type").and_then(Value::as_str),
                Some("video" | "gifv")
            )
        })
    });
    let video_url = ["src_url", "url", "playback_url", "video_url"]
        .iter()
        .find_map(|key| resolve_url(instance, media.and_then(|media| media.get(*key))))
        .or_else(|| {
            attachment.and_then(|item| {
                resolve_url(instance, item.get("url").or_else(|| item.get("remote_url")))
            })
        });
    let thumbnail = resolve_url(
        instance,
        item.get("thumbnail")
            .or_else(|| item.get("thumbnail_url"))
            .or_else(|| item.get("preview_url"))
            .or_else(|| item.get("poster"))
            .or_else(|| item.get("poster_url"))
            .or_else(|| item.get("cover"))
            .or_else(|| item.get("cover_url"))
            .or_else(|| media.and_then(|media| media.get("thumbnail")))
            .or_else(|| media.and_then(|media| media.get("thumbnail_url")))
            .or_else(|| media.and_then(|media| media.get("preview_url")))
            .or_else(|| media.and_then(|media| media.get("poster")))
            .or_else(|| media.and_then(|media| media.get("poster_url")))
            .or_else(|| attachment.and_then(|item| item.get("preview_url")))
            .or_else(|| attachment.and_then(|item| item.get("thumbnail")))
            .or_else(|| attachment.and_then(|item| item.get("preview_remote_url")))
            .or_else(|| attachment.and_then(|item| item.get("remote_url"))),
    );
    let author_value = item.get("account").or_else(|| item.get("user"));
    let account = author_value.map(|value| normalize_account(instance, value));
    let author_name = account
        .as_ref()
        .map(|account| {
            if !account.display_name.is_empty() {
                account.display_name.clone()
            } else {
                account.username.clone()
            }
        })
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "Loops".to_owned());
    let duration = media
        .and_then(|m| m.get("duration"))
        .or_else(|| item.get("duration"))
        .and_then(|v| v.as_u64().or_else(|| v.as_f64().map(|f| f as u64)))
        .unwrap_or(0);
    let views_count = item
        .get("plays_count")
        .or_else(|| item.get("views"))
        .or_else(|| item.get("view_count"))
        .and_then(|v| v.as_u64().or_else(|| v.as_i64().map(|n| n.max(0) as u64)))
        .unwrap_or(0);
    let likes_count = item
        .get("likes_count")
        .or_else(|| item.get("likes"))
        .and_then(|v| v.as_u64().or_else(|| v.as_i64().map(|n| n.max(0) as u64)))
        .unwrap_or(0);
    let comments_count = item
        .get("comments_count")
        .or_else(|| item.get("replies_count"))
        .or_else(|| item.get("comment_count"))
        .or_else(|| item.get("comments").filter(|v| v.is_number()))
        .and_then(|v| v.as_u64().or_else(|| v.as_i64().map(|n| n.max(0) as u64)))
        .unwrap_or(0);
    Video {
        id: item
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        caption: item
            .get("caption")
            .or_else(|| item.get("description"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        thumbnail,
        video_url,
        author_name,
        is_liked: item
            .get("has_liked")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        is_bookmarked: item
            .get("has_bookmarked")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        author_following: author_value
            .and_then(|author| author.get("is_following"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        account,
        duration,
        views_count,
        likes_count,
        comments_count,
    }
}

fn video_action(session: &Session, action: &str, video_id: &str) -> Result<(), String> {
    let client = Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|error| error.to_string())?;
    let url = format!(
        "https://{}/api/v1/video/{action}/{video_id}",
        session.instance
    );
    let response = client
        .post(url)
        .bearer_auth(&session.access_token)
        .send()
        .map_err(|error| format!("Falha ao atualizar vídeo: {error}"))?;
    if response.status().is_success() {
        Ok(())
    } else {
        let status = response.status();
        let body = response.text().unwrap_or_default();
        Err(api_error(status, &body))
    }
}

pub fn set_video_liked(session: &Session, video_id: &str, liked: bool) -> Result<(), String> {
    video_action(session, if liked { "like" } else { "unlike" }, video_id)
}

pub fn set_video_bookmarked(session: &Session, video_id: &str, saved: bool) -> Result<(), String> {
    video_action(
        session,
        if saved { "bookmark" } else { "unbookmark" },
        video_id,
    )
}

pub fn set_account_following(
    session: &Session,
    account_id: &str,
    following: bool,
) -> Result<(), String> {
    let client = Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|error| error.to_string())?;
    let action = if following { "follow" } else { "unfollow" };
    let response = client
        .post(format!(
            "https://{}/api/v1/account/{action}/{account_id}",
            session.instance
        ))
        .bearer_auth(&session.access_token)
        .send()
        .map_err(|error| format!("Falha ao atualizar acompanhamento: {error}"))?;
    if response.status().is_success() {
        Ok(())
    } else {
        let status = response.status();
        let body = response.text().unwrap_or_default();
        Err(api_error(status, &body))
    }
}

fn strip_html_tags(input: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for c in input.chars() {
        if c == '<' {
            inside = true;
        } else if c == '>' {
            inside = false;
        } else if !inside {
            out.push(c);
        }
    }
    out.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .trim()
        .to_string()
}

pub fn fetch_comments(session: &Session, video_id: &str) -> Result<Vec<crate::Comment>, String> {
    let client = Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|error| error.to_string())?;
    let response = client
        .get(format!(
            "https://{}/api/v1/video/comments/{video_id}",
            session.instance
        ))
        .bearer_auth(&session.access_token)
        .send()
        .map_err(|error| format!("Falha ao carregar comentários: {error}"))?;
    let status = response.status();
    let body = response.text().map_err(|error| error.to_string())?;
    if !status.is_success() {
        return Err(api_error(status, &body));
    }
    let payload: Value =
        serde_json::from_str(&body).map_err(|_| "Resposta de comentários inválida.".to_owned())?;
    let data = payload
        .get("data")
        .or_else(|| payload.get("comments"))
        .or_else(|| payload.get("items"))
        .unwrap_or(&payload);
    let comments = data
        .as_array()
        .into_iter()
        .flatten()
        .map(|item| {
            let account = item
                .get("account")
                .or_else(|| item.get("user"))
                .or_else(|| item.get("author"))
                .map(|value| normalize_account(&session.instance, value));

            let id_str = item
                .get("id")
                .and_then(|v| {
                    v.as_str()
                        .map(str::to_owned)
                        .or_else(|| v.as_u64().map(|n| n.to_string()))
                })
                .unwrap_or_default();

            let raw_content = item
                .get("caption")
                .or_else(|| item.get("comment"))
                .or_else(|| item.get("content"))
                .or_else(|| item.get("text"))
                .or_else(|| item.get("body"));

            let content = if let Some(val) = raw_content {
                if let Some(s) = val.as_str() {
                    strip_html_tags(s)
                } else if let Some(obj) = val.as_object() {
                    let text = obj
                        .get("body")
                        .or_else(|| obj.get("text"))
                        .or_else(|| obj.get("content"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    strip_html_tags(text)
                } else {
                    String::new()
                }
            } else {
                String::new()
            };

            crate::Comment {
                id: id_str,
                content,
                account,
                created_at: item
                    .get("created_at")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                media: item
                    .get("media")
                    .or_else(|| item.get("media_attachments"))
                    .or_else(|| item.get("attachments"))
                    .or_else(|| item.get("gif"))
                    .cloned(),
                liked: item
                    .get("liked")
                    .or_else(|| item.get("has_liked"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                likes_count: item
                    .get("likes")
                    .or_else(|| item.get("likes_count"))
                    .and_then(Value::as_u64)
                    .unwrap_or_default(),
            }
        })
        .collect();
    Ok(comments)
}

pub fn set_comment_liked(
    session: &Session,
    video_id: &str,
    comment_id: &str,
    liked: bool,
) -> Result<(), String> {
    let action = if liked { "like" } else { "unlike" };
    let response = Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?
        .post(format!(
            "https://{}/api/v1/comments/{action}/{video_id}/{comment_id}",
            session.instance
        ))
        .bearer_auth(&session.access_token)
        .form(&std::collections::HashMap::<String, String>::new())
        .send()
        .map_err(|e| e.to_string())?;
    if response.status().is_success() {
        Ok(())
    } else {
        let status = response.status();
        let body = response.text().unwrap_or_default();
        Err(api_error(status, &body))
    }
}

pub fn fetch_gifs(session: &Session, query: &str) -> Result<Vec<Value>, String> {
    let try_fetch = |host: &str| -> Result<Option<Vec<Value>>, String> {
        let endpoint = if query.trim().is_empty() { "trending" } else { "search" };
        let mut url = Url::parse(&format!("https://{host}/api/v1/klipy/gifs/{endpoint}"))
            .map_err(|e| e.to_string())?;
        if !query.trim().is_empty() {
            url.query_pairs_mut()
                .append_pair("q", query)
                .append_pair("query", query)
                .append_pair("type", "gifs");
        } else {
            url.query_pairs_mut()
                .append_pair("type", "gifs")
                .append_pair("page", "1");
        }
        let client = Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
            .map_err(|e| e.to_string())?;
        let mut req = client.get(url);
        if !session.access_token.is_empty() && host == session.instance {
            req = req.bearer_auth(&session.access_token);
        }
        let response = req.send().map_err(|e| e.to_string())?;
        let status = response.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !status.is_success() {
            let body = response.text().unwrap_or_default();
            return Err(api_error(status, &body));
        }
        let body = response.text().map_err(|e| e.to_string())?;
        let payload: Value = serde_json::from_str(&body)
            .map_err(|_| "Resposta de GIFs inválida.".to_owned())?;
        let data = payload
            .get("items")
            .or_else(|| payload.get("data"))
            .unwrap_or(&payload);
        Ok(Some(data.as_array().cloned().unwrap_or_default()))
    };

    match try_fetch(&session.instance) {
        Ok(Some(items)) => Ok(items),
        Ok(None) | Err(_) if session.instance != "loops.video" => {
            match try_fetch("loops.video") {
                Ok(Some(items)) => Ok(items),
                Ok(None) => Err("GIFs não encontrados no servidor (HTTP 404).".to_string()),
                Err(e) => Err(e),
            }
        }
        Ok(None) => Err("GIFs não encontrados no servidor (HTTP 404).".to_string()),
        Err(e) => Err(e),
    }
}

pub fn post_gif_comment(session: &Session, video_id: &str, item: &Value) -> Result<(), String> {
    let response = Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?
        .post(format!(
            "https://{}/api/v1/video/comments/{video_id}/media",
            session.instance
        ))
        .bearer_auth(&session.access_token)
        .json(&serde_json::json!({"comment":null,"type":"gifs","item":item}))
        .send()
        .map_err(|e| e.to_string())?;
    if response.status().is_success() {
        Ok(())
    } else {
        let status = response.status();
        let body = response.text().unwrap_or_default();
        Err(api_error(status, &body))
    }
}

pub fn post_comment(session: &Session, video_id: &str, text: &str) -> Result<(), String> {
    let client = Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|error| error.to_string())?;
    let response = client
        .post(format!(
            "https://{}/api/v1/video/comments/{video_id}",
            session.instance
        ))
        .bearer_auth(&session.access_token)
        .json(&serde_json::json!({"comment": text}))
        .send()
        .map_err(|error| format!("Falha ao enviar comentário: {error}"))?;
    if response.status().is_success() {
        Ok(())
    } else {
        let status = response.status();
        let body = response.text().unwrap_or_default();
        Err(api_error(status, &body))
    }
}

fn request_feed(
    client: &Client,
    session: &Session,
    route: &str,
    cursor: Option<&str>,
) -> Result<Value, String> {
    let mut url = Url::parse(&format!("https://{}{}", session.instance, route))
        .map_err(|_| "Endereço do servidor inválido.".to_owned())?;
    if let Some(cursor) = cursor.filter(|value| !value.is_empty()) {
        url.query_pairs_mut().append_pair("cursor", cursor);
    }
    let response = client
        .get(url)
        .bearer_auth(&session.access_token)
        .send()
        .map_err(|error| format!("Falha ao carregar vídeos: {error}"))?;
    let status = response.status();
    let body = response
        .text()
        .map_err(|error| format!("Falha ao ler o feed: {error}"))?;
    if !status.is_success() {
        return Err(api_error(status, &body));
    }
    serde_json::from_str(&body).map_err(|_| "O servidor retornou um feed inválido.".into())
}

pub fn fetch_feed(
    session: &Session,
    scope: FeedScope,
    cursor: Option<&str>,
) -> Result<FeedPage, String> {
    let client = Client::builder().timeout(Duration::from_secs(35))
        .user_agent("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 Chrome/124.0.0.0 Safari/537.36 LoopsDesktop/1.0")
        .build().map_err(|error| format!("Não foi possível preparar a conexão: {error}"))?;
    let route = match scope {
        FeedScope::Following => "/api/v1/feed/following",
        FeedScope::Local => "/api/v1/feed/for-you",
        FeedScope::ForYou => "/api/v0/feed/recommended",
    };
    let payload = match request_feed(&client, session, route, cursor) {
        Ok(payload) => payload,
        Err(error) if matches!(scope, FeedScope::ForYou) => {
            let _ = error;
            request_feed(&client, session, "/api/v1/feed/for-you", cursor)?
        }
        Err(error) => return Err(error),
    };
    let next_cursor = payload
        .get("meta")
        .and_then(|meta| meta.get("next_cursor"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let data = payload
        .get("data")
        .or_else(|| payload.get("items"))
        .or_else(|| payload.get("videos"))
        .unwrap_or(&payload);
    let videos = data
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| normalize_video(&session.instance, item))
                .filter(|video| video.video_url.is_some())
                .collect()
        })
        .unwrap_or_default();
    Ok(FeedPage {
        videos,
        next_cursor,
    })
}
