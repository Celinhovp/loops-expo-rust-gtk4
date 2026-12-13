//! Desktop OAuth authorization and localhost callback handling.

use crate::{Account, Session};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::blocking::Client;
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;
use std::time::{Duration, Instant};
use url::Url;

const SCOPES: &str = "user:read user:write video:create video:read";
const CALLBACK_TIMEOUT: Duration = Duration::from_secs(600);

pub fn normalize_instance(input: &str) -> Result<String, String> {
    let mut host = input.trim().to_ascii_lowercase();
    for prefix in ["https://", "http://"] {
        if let Some(rest) = host.strip_prefix(prefix) {
            host = rest.to_owned();
            break;
        }
    }
    while host.ends_with('/') {
        host.pop();
    }
    if host.is_empty() || host.contains('/') || host.chars().any(char::is_whitespace) {
        return Err("Digite apenas o endereço do servidor, por exemplo loops.video.".into());
    }
    let parsed = Url::parse(&format!("https://{host}"))
        .map_err(|_| "Endereço do servidor inválido.".to_owned())?;
    if parsed.host_str().is_none() || parsed.username() != "" || parsed.password().is_some() {
        return Err("Endereço do servidor inválido.".into());
    }
    Ok(host)
}

fn random_state() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes)
        .map_err(|error| format!("Não foi possível gerar o estado OAuth: {error}"))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn error_detail(status: reqwest::StatusCode, body: &str) -> String {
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
        .unwrap_or_else(|| body.chars().take(400).collect());
    if detail.is_empty() {
        format!("HTTP {status}")
    } else {
        format!("HTTP {status}: {detail}")
    }
}

fn send_callback_response(stream: &mut TcpStream, success: bool) {
    let (title, message, accent) = if success {
        (
            "Autorização concluída!",
            "Sua conta do Loops foi conectada. Você já pode fechar esta aba e voltar ao aplicativo.",
            "#3b82f6",
        )
    } else {
        (
            "Não foi possível autorizar",
            "O retorno de autorização não passou pela validação. Volte ao aplicativo e tente novamente.",
            "#ef4444",
        )
    };
    let body = format!(
        "<!doctype html><html lang=\"pt-BR\"><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\"><title>Loops</title><style>body{{font:16px system-ui;background:#121212;color:#eee;display:grid;place-items:center;min-height:90vh}}main{{background:#1e1e1e;border:1px solid #333;border-radius:16px;padding:2rem;max-width:32rem}}h1{{color:{accent}}}p{{color:#aaa;line-height:1.6}}</style><main><h1>{title}</h1><p>{message}</p></main></html>"
    );
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n{}",
        body.len(),
        body
    );
    let _ = stream.write_all(response.as_bytes());
}

fn receive_callback(listener: TcpListener, expected_state: &str) -> Result<String, String> {
    listener
        .set_nonblocking(true)
        .map_err(|error| format!("Não foi possível iniciar o retorno OAuth: {error}"))?;
    let deadline = Instant::now() + CALLBACK_TIMEOUT;
    while Instant::now() < deadline {
        match listener.accept() {
            Ok((mut stream, _)) => {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut request_line = String::new();
                let read_result = BufReader::new(&mut stream).read_line(&mut request_line);
                if read_result.is_err() || request_line.len() > 8192 {
                    continue;
                }
                let target = request_line.split_whitespace().nth(1).unwrap_or("/");
                let parsed = Url::parse(&format!("http://127.0.0.1{target}"));
                let Ok(callback) = parsed else {
                    continue;
                };
                if callback.path() != "/oauth-callback" {
                    let _ = stream.write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                    continue;
                }
                let params = callback
                    .query_pairs()
                    .collect::<std::collections::HashMap<_, _>>();
                let received_state = params
                    .get("state")
                    .map(|value| value.as_ref())
                    .unwrap_or_default();
                let state_valid = received_state.len() == expected_state.len()
                    && received_state
                        .as_bytes()
                        .iter()
                        .zip(expected_state.as_bytes())
                        .fold(0u8, |difference, (left, right)| difference | (left ^ right))
                        == 0;
                if !state_valid {
                    send_callback_response(&mut stream, false);
                    continue;
                }
                if let Some(error) = params
                    .get("error_description")
                    .or_else(|| params.get("error"))
                {
                    send_callback_response(&mut stream, false);
                    return Err(format!("Autorização recusada: {error}"));
                }
                let code = params
                    .get("code")
                    .map(|value| value.as_ref())
                    .unwrap_or_default();
                if code.is_empty() {
                    send_callback_response(&mut stream, false);
                    return Err("O servidor retornou sem um código de autorização.".into());
                }
                send_callback_response(&mut stream, true);
                return Ok(code.to_owned());
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(100));
            }
            Err(error) => return Err(format!("Falha no retorno local OAuth: {error}")),
        }
    }
    Err("Tempo limite de autorização esgotado. Tente novamente.".into())
}

fn response_json(response: reqwest::blocking::Response) -> Result<Value, String> {
    let status = response.status();
    let body = response
        .text()
        .map_err(|error| format!("Falha ao ler resposta do servidor: {error}"))?;
    if !status.is_success() {
        return Err(error_detail(status, &body));
    }
    serde_json::from_str(&body)
        .map_err(|_| "O servidor retornou uma resposta JSON inválida.".into())
}

/// Complete the browser OAuth flow; `open_url` is dispatched to the GTK main loop.
pub fn complete_login<F>(instance_input: &str, open_url: F) -> Result<Session, String>
where
    F: FnOnce(String) + Send + 'static,
{
    let instance = normalize_instance(instance_input)?;
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .map_err(|error| format!("Não foi possível abrir a porta local para o login: {error}"))?;
    let port = listener
        .local_addr()
        .map_err(|error| error.to_string())?
        .port();
    let redirect_uri = format!("http://127.0.0.1:{port}/oauth-callback");
    let state = random_state()?;
    let client = Client::builder()
        .timeout(Duration::from_secs(30))
        .user_agent("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 Chrome/124.0.0.0 Safari/537.36 LoopsDesktop/1.0")
        .build()
        .map_err(|error| format!("Não foi possível preparar conexão segura: {error}"))?;

    let registration = client
        .post(format!("https://{instance}/api/v1/apps"))
        .multipart(
            reqwest::blocking::multipart::Form::new()
                .text("client_name", "Loops Desktop GTK4")
                .text("redirect_uris[]", redirect_uri.clone())
                .text("scopes", SCOPES)
                .text("website", "https://joinloops.org"),
        )
        .send()
        .map_err(|error| format!("Falha ao conectar ao servidor: {error}"))?;
    let app = response_json(registration)?;
    let client_id = app
        .get("client_id")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "O servidor não retornou o identificador do aplicativo.".to_owned())?
        .to_owned();
    let client_secret = app
        .get("client_secret")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "O servidor não retornou o segredo do aplicativo.".to_owned())?
        .to_owned();

    let mut authorize = Url::parse(&format!("https://{instance}/oauth/authorize"))
        .map_err(|_| "Endereço do servidor inválido.".to_owned())?;
    authorize
        .query_pairs_mut()
        .append_pair("client_id", &client_id)
        .append_pair("scope", SCOPES)
        .append_pair("redirect_uri", &redirect_uri)
        .append_pair("response_type", "code")
        .append_pair("state", &state);
    open_url(authorize.to_string());

    let code = receive_callback(listener, &state)?;
    let token_response = client
        .post(format!("https://{instance}/oauth/token"))
        .form(&[
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("client_id", client_id.as_str()),
            ("client_secret", client_secret.as_str()),
            ("redirect_uri", redirect_uri.as_str()),
        ])
        .send()
        .map_err(|error| format!("Falha ao trocar o código por um token: {error}"))?;
    let token_data = response_json(token_response)?;
    let access_token = token_data
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "O servidor não retornou um token de acesso válido.".to_owned())?
        .to_owned();

    let account_response = client
        .get(format!("https://{instance}/api/v1/account/info/self"))
        .bearer_auth(&access_token)
        .send()
        .map_err(|error| {
            format!("O token foi recebido, mas o perfil não pôde ser carregado: {error}")
        })?;
    let account_data = response_json(account_response)?;
    let account_value = account_data.get("data").cloned().unwrap_or(account_data);
    let account: Account = serde_json::from_value(account_value)
        .map_err(|_| "O token foi recebido, mas o perfil retornado é inválido.".to_owned())?;

    Ok(Session {
        instance,
        access_token,
        refresh_token: token_data
            .get("refresh_token")
            .and_then(Value::as_str)
            .map(str::to_owned),
        client_id: Some(client_id),
        client_secret: Some(client_secret),
        account: Some(account),
    })
}
