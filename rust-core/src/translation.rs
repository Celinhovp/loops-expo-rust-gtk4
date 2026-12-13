//! Offline Argos translation using native Rust bindings to CTranslate2 and
//! SentencePiece. Inference never sends comment text to a remote service.

use ct2rs::{Config, TranslationOptions, Translator};
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs::{self, File};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::Duration;
use zip::ZipArchive;

const ARGOS_INDEX_URL: &str =
    "https://raw.githubusercontent.com/argosopentech/argospm-index/main/index.json";

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct TranslationResult {
    pub translated_text: Option<String>,
    pub source_language: String,
}

pub fn translate_comment(text: &str, target_language: &str) -> Result<TranslationResult, String> {
    let text = text.trim();
    let mut target = normalize_code(target_language);
    if target.is_empty() {
        target = normalize_code(&crate::system_language_code());
    }
    if target.is_empty() {
        target = "pt".to_owned();
    }
    if text.is_empty() {
        return Err("Não há texto para traduzir.".to_owned());
    }
    if text.chars().count() > 4000 {
        return Err("O comentário é longo demais para traduzir.".to_owned());
    }
    let source = detect_language(text)?;
    if source == target {
        return Ok(TranslationResult {
            translated_text: None,
            source_language: source,
        });
    }

    let data_dir = data_directory()?.join("loops/translation/argos");
    let packages_dir = data_dir.join("packages");
    fs::create_dir_all(&packages_dir)
        .map_err(|error| format!("Não foi possível criar o diretório dos modelos: {error}"))?;
    let index = load_index(&data_dir)?;
    let direct = find_pair(&index, &source, &target);
    let route = if direct.is_some() {
        vec![(source.clone(), target.clone())]
    } else {
        vec![
            (source.clone(), "en".to_owned()),
            ("en".to_owned(), target.clone()),
        ]
    };
    let mut current = text.to_owned();
    for (from, to) in route {
        let package = find_pair(&index, &from, &to)
            .ok_or_else(|| format!("Não há modelo aberto disponível para {from} → {to}."))?;
        let model = ensure_model(&package, &packages_dir)?;
        current = translate_with_model(&current, &model)?;
    }
    Ok(TranslationResult {
        translated_text: Some(current),
        source_language: source,
    })
}

fn normalize_code(code: &str) -> String {
    match code.trim().to_ascii_lowercase().as_str() {
        "zh-cn" | "cmn" => "zh".to_owned(),
        "zh-tw" => "zt".to_owned(),
        value if value.len() == 2 && value.bytes().all(|byte| byte.is_ascii_lowercase()) => {
            value.to_owned()
        }
        _ => String::new(),
    }
}

fn detect_language(text: &str) -> Result<String, String> {
    let lower = text.to_lowercase();
    let words: Vec<&str> = lower.split_whitespace().collect();

    // Heurística rápida para comentários curtos comuns
    let pt_markers = ["muito", "legal", "bom", "boa", "lindo", "linda", "parabens", "parabéns", "demais", "maravilha", "valeu", "show", "obrigado", "obrigada", "você", "voce", "não", "nao"];
    let en_markers = ["the", "this", "that", "cool", "great", "awesome", "nice", "love", "good", "amazing", "wow", "funny", "bro", "dude", "video", "omg", "best"];
    let es_markers = ["muy", "bueno", "buena", "hermoso", "hermosa", "gracias", "genial", "increible", "increíble", "amigo", "amiga"];

    let count_matches = |markers: &[&str]| -> usize {
        words.iter().filter(|w| markers.contains(&w.trim_matches(|c: char| !c.is_alphabetic()))).count()
    };

    let pt_count = count_matches(&pt_markers);
    let en_count = count_matches(&en_markers);
    let es_count = count_matches(&es_markers);

    if pt_count > 0 && pt_count >= en_count && pt_count >= es_count {
        return Ok("pt".to_owned());
    } else if es_count > 0 && es_count > en_count {
        return Ok("es".to_owned());
    } else if en_count > 0 {
        return Ok("en".to_owned());
    }

    let allowlist = vec![
        whatlang::Lang::Por,
        whatlang::Lang::Eng,
        whatlang::Lang::Spa,
        whatlang::Lang::Fra,
        whatlang::Lang::Deu,
        whatlang::Lang::Ita,
        whatlang::Lang::Nld,
        whatlang::Lang::Rus,
        whatlang::Lang::Cmn,
        whatlang::Lang::Jpn,
        whatlang::Lang::Kor,
        whatlang::Lang::Ara,
        whatlang::Lang::Hin,
        whatlang::Lang::Tur,
        whatlang::Lang::Pol,
        whatlang::Lang::Ukr,
        whatlang::Lang::Swe,
        whatlang::Lang::Dan,
        whatlang::Lang::Fin,
        whatlang::Lang::Ces,
        whatlang::Lang::Ell,
        whatlang::Lang::Heb,
        whatlang::Lang::Ind,
        whatlang::Lang::Vie,
        whatlang::Lang::Tha,
        whatlang::Lang::Ron,
        whatlang::Lang::Hun,
        whatlang::Lang::Bul,
        whatlang::Lang::Cat,
        whatlang::Lang::Slk,
        whatlang::Lang::Pes,
    ];
    let detector = whatlang::Detector::with_allowlist(allowlist);
    let detected = detector.detect(text);
    let lang = match detected {
        Some(info) if info.confidence() >= 0.15 || !text.chars().any(|c| c.is_ascii_alphabetic()) => info.lang(),
        _ => {
            if text.chars().any(|c| c.is_ascii_alphabetic()) {
                return Ok("en".to_owned());
            }
            return Err("Não foi possível reconhecer o idioma deste comentário.".to_owned());
        }
    };

    let code = match lang.code() {
        "eng" => "en",
        "por" => "pt",
        "spa" => "es",
        "fra" => "fr",
        "deu" => "de",
        "rus" => "ru",
        "cmn" => "zh",
        "ita" => "it",
        "nld" => "nl",
        "jpn" => "ja",
        "kor" => "ko",
        "ara" => "ar",
        "hin" => "hi",
        "tur" => "tr",
        "pol" => "pl",
        "ukr" => "uk",
        "swe" => "sv",
        "dan" => "da",
        "fin" => "fi",
        "nor" => "no",
        "ces" => "cs",
        "ell" => "el",
        "heb" => "he",
        "ind" => "id",
        "vie" => "vi",
        "tha" => "th",
        "ron" => "ro",
        "hun" => "hu",
        "bul" => "bg",
        "hrv" => "hr",
        "srp" => "sr",
        "cat" => "ca",
        "slk" => "sk",
        "lit" => "lt",
        "lav" => "lv",
        "est" => "et",
        "ben" => "bn",
        "urd" => "ur",
        "fas" => "fa",
        "yid" => "yi",
        "epo" => "eo",
        "afr" => "af",
        "tgl" => "tl",
        "mya" => "my",
        "nep" => "ne",
        "tam" => "ta",
        "tel" => "te",
        "kan" => "kn",
        "guj" => "gu",
        "mar" => "mr",
        "pan" => "pa",
        "khm" => "km",
        "sin" => "si",
        "slv" => "sl",
        "bel" => "be",
        "kat" => "ka",
        "hye" => "hy",
        "uzb" => "uz",
        "aze" => "az",
        "jav" => "jv",
        _ => {
            return Err(format!(
                "O idioma detectado ({}) ainda não tem código compatível com os modelos Argos.",
                lang.eng_name()
            ));
        }
    };
    Ok(code.to_owned())
}

fn data_directory() -> Result<PathBuf, String> {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
        .ok_or_else(|| "Diretório de dados indisponível.".to_owned())
}

fn client() -> Result<Client, String> {
    Client::builder()
        .timeout(Duration::from_secs(90))
        .user_agent("LoopsGTK4-Rust/1.0 (local comment translation)")
        .build()
        .map_err(|error| error.to_string())
}

fn load_index(data_dir: &Path) -> Result<Vec<Value>, String> {
    let path = data_dir.join("index.json");
    if path.is_file() {
        if let Ok(bytes) = fs::read(&path) {
            if let Ok(index) = serde_json::from_slice::<Vec<Value>>(&bytes) {
                return Ok(index);
            }
        }
    }
    let response = client()?
        .get(ARGOS_INDEX_URL)
        .send()
        .map_err(|error| format!("Não foi possível obter a lista de modelos locais: {error}"))?;
    if !response.status().is_success() {
        return Err(format!(
            "Não foi possível obter os modelos (HTTP {}).",
            response.status()
        ));
    }
    let bytes = response.bytes().map_err(|error| error.to_string())?;
    let index: Vec<Value> = serde_json::from_slice(&bytes)
        .map_err(|error| format!("Lista de modelos inválida: {error}"))?;
    write_atomic(&path, &bytes)?;
    Ok(index)
}

fn find_pair(index: &[Value], from: &str, to: &str) -> Option<Value> {
    index
        .iter()
        .find(|item| {
            item.get("type")
                .and_then(Value::as_str)
                .unwrap_or("translate")
                == "translate"
                && item
                    .get("from_code")
                    .and_then(Value::as_str)
                    .map(normalize_code)
                    .as_deref()
                    == Some(from)
                && item
                    .get("to_code")
                    .and_then(Value::as_str)
                    .map(normalize_code)
                    .as_deref()
                    == Some(to)
        })
        .cloned()
}

fn ensure_model(item: &Value, packages_dir: &Path) -> Result<PathBuf, String> {
    let from = item
        .get("from_code")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let to = item
        .get("to_code")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let version = item
        .get("package_version")
        .and_then(Value::as_str)
        .unwrap_or("1");
    let safe_version: String = version
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "_.-".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    let destination = packages_dir.join(format!(
        "{}_{}_{}",
        normalize_code(from),
        normalize_code(to),
        safe_version
    ));
    if is_usable_model(&destination) {
        prepare_model_tokenizers(&destination)?;
        return Ok(destination);
    }
    let url = item
        .get("links")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .find(|link| link.starts_with("https://"))
        .ok_or_else(|| format!("O modelo {from} → {to} não tem um link HTTPS válido."))?;
    let response = client()?
        .get(url)
        .send()
        .map_err(|error| format!("Não foi possível baixar o modelo {from} → {to}: {error}"))?;
    if !response.status().is_success() {
        return Err(format!(
            "Não foi possível baixar o modelo {from} → {to} (HTTP {}).",
            response.status()
        ));
    }
    let archive_bytes = response.bytes().map_err(|error| error.to_string())?;
    if archive_bytes.len() > 1024 * 1024 * 1024 {
        return Err("O pacote do modelo ultrapassa 1 GB.".to_owned());
    }
    let temporary = destination.with_extension("installing");
    if temporary.exists() {
        fs::remove_dir_all(&temporary).map_err(|error| error.to_string())?;
    }
    fs::create_dir_all(&temporary).map_err(|error| error.to_string())?;
    let extracted = extract_archive(&archive_bytes, &temporary);
    if let Err(error) = extracted {
        let _ = fs::remove_dir_all(&temporary);
        return Err(error);
    }
    flatten_single_root(&temporary)?;
    if !is_usable_model(&temporary) {
        let _ = fs::remove_dir_all(&temporary);
        return Err("O modelo baixado não tem o formato Argos esperado.".to_owned());
    }
    prepare_model_tokenizers(&temporary)?;
    if destination.exists() {
        fs::remove_dir_all(&destination).map_err(|error| error.to_string())?;
    }
    fs::rename(&temporary, &destination).map_err(|error| error.to_string())?;
    Ok(destination)
}

fn extract_archive(bytes: &[u8], destination: &Path) -> Result<(), String> {
    let mut archive = ZipArchive::new(Cursor::new(bytes))
        .map_err(|error| format!("Pacote Argos inválido: {error}"))?;
    let mut expanded_bytes = 0u64;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|error| error.to_string())?;
        let relative = entry
            .enclosed_name()
            .ok_or_else(|| "O arquivo do modelo contém um caminho inválido.".to_owned())?;
        expanded_bytes = expanded_bytes.saturating_add(entry.size());
        if expanded_bytes > 2 * 1024 * 1024 * 1024 {
            return Err("O modelo compactado expande para mais de 2 GB.".to_owned());
        }
        let output = destination.join(relative);
        if entry.is_dir() {
            fs::create_dir_all(&output).map_err(|error| error.to_string())?;
        } else {
            if let Some(parent) = output.parent() {
                fs::create_dir_all(parent).map_err(|error| error.to_string())?;
            }
            let mut file = File::create(&output).map_err(|error| error.to_string())?;
            std::io::copy(&mut entry, &mut file).map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

fn find_metadata_dir(root: &Path, depth: usize) -> Option<PathBuf> {
    if root.join("metadata.json").is_file() {
        return Some(root.to_path_buf());
    }
    if depth == 0 {
        return None;
    }
    if let Ok(entries) = fs::read_dir(root) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.starts_with('.') || name == "__MACOSX" {
                    continue;
                }
                if let Some(found) = find_metadata_dir(&p, depth - 1) {
                    return Some(found);
                }
            }
        }
    }
    None
}

fn flatten_single_root(root: &Path) -> Result<(), String> {
    if root.join("metadata.json").is_file() {
        return Ok(());
    }
    let Some(container) = find_metadata_dir(root, 2) else {
        return Ok(());
    };
    if container == root {
        return Ok(());
    }
    for entry in fs::read_dir(&container).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let target = root.join(entry.file_name());
        if !target.exists() {
            fs::rename(entry.path(), target).map_err(|error| error.to_string())?;
        }
    }
    let _ = fs::remove_dir_all(&container);
    Ok(())
}

fn find_spm_file(path: &Path) -> Option<PathBuf> {
    for candidate in [
        path.join("sentencepiece.model"),
        path.join("sentencepiece.bpe.model"),
        path.join("bpe.model"),
        path.join("model").join("source.spm"),
    ] {
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn is_usable_model(path: &Path) -> bool {
    let has_model_dir = path.join("model").is_dir();
    let has_spm = find_spm_file(path).is_some()
        || path.join("model").join("vocabulary.txt").is_file()
        || path.join("model").join("shared_vocabulary.txt").is_file();
    path.join("metadata.json").is_file() && has_model_dir && has_spm
}

fn prepare_model_tokenizers(package: &Path) -> Result<(), String> {
    let model = package.join("model");
    if let Some(spm) = find_spm_file(package) {
        for filename in ["source.spm", "target.spm"] {
            let path = model.join(filename);
            if !path.is_file() {
                fs::copy(&spm, path).map_err(|error| error.to_string())?;
            }
        }
    }
    Ok(())
}

fn translate_with_model(text: &str, package: &Path) -> Result<String, String> {
    let metadata: Value = serde_json::from_slice(
        &fs::read(package.join("metadata.json")).map_err(|error| error.to_string())?,
    )
    .map_err(|error| format!("Metadados do modelo inválidos: {error}"))?;
    let target_prefix = metadata
        .get("target_prefix")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let translator = Translator::new(package.join("model"), &Config::default())
        .map_err(|error| format!("Não foi possível iniciar o modelo local: {error}"))?;
    let options = TranslationOptions {
        beam_size: 2,
        length_penalty: 0.2,
        ..Default::default()
    };
    let sources = [text];
    let translated = if target_prefix.is_empty() {
        translator.translate_batch(&sources, &options, None)
    } else {
        let prefixes = vec![vec![target_prefix]];
        translator.translate_batch_with_target_prefix(&sources, &prefixes, &options, None)
    }
    .map_err(|error| format!("Falha na inferência local: {error}"))?;
    let output = translated
        .into_iter()
        .next()
        .map(|(text, _)| text)
        .unwrap_or_default();
    let output = output
        .strip_prefix(target_prefix)
        .unwrap_or(&output)
        .replace('\u{2581}', " ");
    let output = if !text.contains('_') {
        output.replace('_', " ")
    } else {
        output
    };
    let output = output.split_whitespace().collect::<Vec<_>>().join(" ");
    if output.is_empty() {
        Err("O modelo local não retornou uma tradução.".to_owned())
    } else {
        Ok(output)
    }
}

#[derive(Debug, Clone)]
pub struct InstalledModel {
    pub from: String,
    pub to: String,
    pub dir_name: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct AvailablePair {
    pub from: String,
    pub to: String,
    pub from_name: String,
    pub to_name: String,
}

fn dir_size_bytes(path: &Path) -> u64 {
    let mut total = 0u64;
    if let Ok(entries) = fs::read_dir(path) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                total = total.saturating_add(dir_size_bytes(&p));
            } else if let Ok(meta) = p.metadata() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}

pub fn list_installed_models() -> Result<Vec<InstalledModel>, String> {
    let packages_dir = data_directory()?.join("loops/translation/argos/packages");
    if !packages_dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut models = Vec::new();
    let entries = fs::read_dir(&packages_dir).map_err(|e| e.to_string())?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() || !is_usable_model(&path) {
            continue;
        }
        let dir_name = entry.file_name().to_string_lossy().to_string();
        let meta: Value = fs::read(path.join("metadata.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or(Value::Null);
        let from = meta
            .get("from_code")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| dir_name.split('_').next().unwrap_or("?").to_owned());
        let to = meta
            .get("to_code")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| dir_name.split('_').nth(1).unwrap_or("?").to_owned());
        let size_bytes = dir_size_bytes(&path);
        models.push(InstalledModel {
            from,
            to,
            dir_name,
            size_bytes,
        });
    }
    models.sort_by(|a, b| a.from.cmp(&b.from).then_with(|| a.to.cmp(&b.to)));
    Ok(models)
}

pub fn remove_installed_model(dir_name: &str) -> Result<(), String> {
    if dir_name.is_empty() || dir_name.contains("..") || dir_name.contains('/') {
        return Err("Nome de modelo inválido.".to_owned());
    }
    let path = data_directory()?
        .join("loops/translation/argos/packages")
        .join(dir_name);
    if path.is_dir() {
        fs::remove_dir_all(&path).map_err(|e| format!("Falha ao remover modelo: {e}"))?;
    }
    Ok(())
}

pub fn list_available_pairs() -> Result<Vec<AvailablePair>, String> {
    let data_dir = data_directory()?.join("loops/translation/argos");
    fs::create_dir_all(&data_dir).map_err(|e| e.to_string())?;
    let index = load_index(&data_dir)?;
    let mut pairs: Vec<AvailablePair> = index
        .into_iter()
        .filter_map(|entry| {
            let from = entry.get("from_code").and_then(Value::as_str)?.to_owned();
            let to = entry.get("to_code").and_then(Value::as_str)?.to_owned();
            let from_name = entry
                .get("from_name")
                .and_then(Value::as_str)
                .unwrap_or(&from)
                .to_owned();
            let to_name = entry
                .get("to_name")
                .and_then(Value::as_str)
                .unwrap_or(&to)
                .to_owned();
            Some(AvailablePair {
                from,
                to,
                from_name,
                to_name,
            })
        })
        .collect();
    pairs.sort_by(|a, b| a.from.cmp(&b.from).then_with(|| a.to.cmp(&b.to)));
    Ok(pairs)
}

pub fn install_model_pair(from: &str, to: &str) -> Result<(), String> {
    let data_dir = data_directory()?.join("loops/translation/argos");
    let packages_dir = data_dir.join("packages");
    fs::create_dir_all(&packages_dir)
        .map_err(|error| format!("Não foi possível criar o diretório dos modelos: {error}"))?;
    let index = load_index(&data_dir)?;
    let package = find_pair(&index, from, to)
        .ok_or_else(|| format!("Não há modelo disponível para {from} → {to}."))?;
    ensure_model(&package, &packages_dir)?;
    Ok(())
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let temporary = path.with_extension("tmp");
    fs::write(&temporary, bytes).map_err(|error| error.to_string())?;
    fs::rename(&temporary, path).map_err(|error| error.to_string())
}
