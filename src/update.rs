//! Önfrissítés GitHub Releases-ből, minisign aláírás-ellenőrzéssel.
//! Fordításkor a `GM_REPO` ("tulajdonos/repo") és `GM_PUBKEY` környezeti változó kapcsolja be.

use std::io::Read;
use std::sync::Arc;

const REPO: Option<&str> = option_env!("GM_REPO");
const PUBKEY: Option<&str> = option_env!("GM_PUBKEY");
const ASSET: &str = "gm-launcher.exe";

pub enum Status {
    Disabled,
    UpToDate,
    Updated(String),
    Failed(String),
}

fn version(v: &str) -> Vec<u32> {
    v.trim_start_matches('v')
        .split('.')
        .map(|p| p.parse().unwrap_or(0))
        .collect()
}

pub fn check_and_apply() -> Status {
    let (Some(repo), Some(key)) = (REPO, PUBKEY) else { return Status::Disabled };
    if repo.is_empty() || key.is_empty() {
        return Status::Disabled;
    }
    match run(repo, key) {
        Ok(s) => s,
        Err(e) => Status::Failed(e),
    }
}

fn run(repo: &str, key: &str) -> Result<Status, String> {
    let err = |e: &dyn std::fmt::Display| e.to_string();
    let tls = native_tls::TlsConnector::new().map_err(|e| err(&e))?;
    let agent = ureq::AgentBuilder::new()
        .tls_connector(Arc::new(tls))
        .timeout(std::time::Duration::from_secs(60))
        .build();
    let get = |url: &str| -> Result<Vec<u8>, String> {
        let mut data = Vec::new();
        agent
            .get(url)
            .set("User-Agent", "gm-launcher")
            .call()
            .map_err(|e| err(&e))?
            .into_reader()
            .take(100 << 20)
            .read_to_end(&mut data)
            .map_err(|e| err(&e))?;
        Ok(data)
    };

    let release = get(&format!("https://api.github.com/repos/{repo}/releases/latest"))?;
    let release: serde_json::Value = serde_json::from_slice(&release).map_err(|e| err(&e))?;
    let tag = release["tag_name"].as_str().ok_or("nincs kiadás")?;
    if version(tag) <= version(env!("CARGO_PKG_VERSION")) {
        return Ok(Status::UpToDate);
    }
    let asset_url = |name: &str| {
        release["assets"]
            .as_array()
            .and_then(|a| a.iter().find(|x| x["name"] == name))
            .and_then(|x| x["browser_download_url"].as_str())
            .ok_or_else(|| format!("hiányzik a kiadásból: {name}"))
    };
    let exe = get(asset_url(ASSET)?)?;
    let sig = get(asset_url(&format!("{ASSET}.minisig"))?)?;

    let key = minisign_verify::PublicKey::from_base64(key).map_err(|e| err(&e))?;
    let sig = minisign_verify::Signature::decode(&String::from_utf8_lossy(&sig)).map_err(|e| err(&e))?;
    key.verify(&exe, &sig, false)
        .map_err(|_| "az aláírás nem egyezik, a frissítést eldobtam".to_string())?;
    // Az aláírt megjegyzés tartalmazza a verziót, így egy régi aláírt exe nem adható el újként.
    if !sig.trusted_comment().split_whitespace().any(|w| w == tag) {
        return Err("az aláírás nem ehhez a verzióhoz tartozik".into());
    }

    let tmp = std::env::temp_dir().join(format!("gm-launcher-{tag}.exe"));
    std::fs::write(&tmp, &exe).map_err(|e| err(&e))?;
    let replaced = self_replace::self_replace(&tmp).map_err(|e| err(&e));
    let _ = std::fs::remove_file(&tmp);
    replaced?;
    Ok(Status::Updated(tag.to_string()))
}
