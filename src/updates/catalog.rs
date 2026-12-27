//! GitHub holds immutable, independently versioned component releases. The
//! repository listing is a discovery hint. Only signed metadata authorizes bytes.
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use ring::signature;
use serde::{Deserialize, Serialize};
use std::time::Duration;

const API: &str = "https://api.github.com/repos/Seavenly/collie/releases";
const DOWNLOAD: &str = "https://github.com/Seavenly/collie/releases/download";
const REX: &str = "https://blob.superlogical.com/api/releases/rex/stable";
const PUBLIC: &str = include_str!("../../assets/release-public.pem");

#[derive(Clone, Deserialize, Serialize, Debug)]
pub(super) struct Asset {
    pub name: String,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Clone, Deserialize, Debug)]
pub(super) struct Release {
    schema: u8,
    pub tag: String,
    pub commit: String,
    pub assets: Vec<Asset>,
    #[serde(rename = "versionCode")]
    pub code: Option<u64>,
}

#[derive(Deserialize)]
struct Listing {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<File>,
}
#[derive(Deserialize)]
struct File {
    name: String,
}

pub(super) fn numeric(value: &str) -> Option<[u32; 3]> {
    let mut parts = value.strip_prefix('v').unwrap_or(value).split('.');
    let mut out = [0; 3];
    for n in &mut out {
        let p = parts.next()?;
        *n = p.parse().ok()?;
        if n.to_string() != p {
            return None;
        }
    }
    parts.next().is_none().then_some(out)
}

fn key(tag: &str, component: &str, previews: bool) -> Option<([u32; 3], u32)> {
    let rest = tag.strip_prefix(&format!("{component}-v"))?;
    let (version, rank) = if let Some((v, p)) = rest.split_once("-preview.") {
        if !previews || !p.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        (v, p.parse().ok()?)
    } else {
        (rest, u32::MAX)
    };
    Some((numeric(version)?, rank))
}

pub(super) fn http() -> ureq::Agent {
    ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(4)
        .timeout_global(Some(Duration::from_secs(30)))
        .user_agent("Collie-Updater")
        .build()
        .into()
}

fn get(agent: &ureq::Agent, url: &str, max: u64) -> Result<Vec<u8>> {
    let mut r = agent.get(url).call()?;
    ensure!(r.status() == 200, "Unexpected update response");
    Ok(r.body_mut().with_config().limit(max).read_to_vec()?)
}

impl Release {
    pub fn version(&self) -> &str {
        self.tag
            .split_once("-v")
            .unwrap()
            .1
            .split('-')
            .next()
            .unwrap()
    }
    pub fn newer(&self, current: &str) -> bool {
        numeric(current).is_some_and(|v| numeric(self.version()).is_some_and(|n| n > v))
    }
    pub fn asset(&self, target: &str) -> Option<&Asset> {
        let name = if self.tag.starts_with("android-") {
            format!("collie-android-{}-arm64-v8a.apk", self.version())
        } else {
            format!(
                "collie-{}-{}-{target}.tar.gz",
                self.tag.split('-').next()?,
                &self.commit[..12]
            )
        };
        self.assets.iter().find(|a| a.name == name)
    }
    pub fn compressed_apk(&self) -> Option<&Asset> {
        if !self.tag.starts_with("android-") {
            return None;
        }
        let apk = self.asset("android")?;
        self.assets.iter().find(|a| {
            a.name.strip_suffix(".gz") == Some(apk.name.as_str())
                && (1..apk.bytes).contains(&a.bytes)
        })
    }

    #[cfg(not(target_os = "android"))]
    pub fn url(&self, asset: &Asset) -> String {
        format!("{DOWNLOAD}/{}/{}", self.tag, asset.name)
    }
}

fn verify(tag: &str, bytes: &[u8], sig: &[u8], public: &[u8]) -> Result<Release> {
    signature::UnparsedPublicKey::new(&signature::ED25519, public)
        .verify(bytes, sig)
        .map_err(|_| anyhow::anyhow!("Invalid Collie release signature"))?;
    let m: Release = serde_json::from_slice(bytes)?;
    ensure!(
        m.schema == 1
            && m.tag == tag
            && m.commit.len() == 40
            && m.commit.bytes().all(|c| c.is_ascii_hexdigit()),
        "Invalid release identity"
    );
    ensure!(
        !m.assets.is_empty()
            && m.assets
                .iter()
                .all(|a| (1..=512 * 1024 * 1024).contains(&a.bytes)
                    && a.sha256.len() == 64
                    && a.sha256.bytes().all(|c| c.is_ascii_hexdigit())),
        "Invalid release asset"
    );
    ensure!(
        !tag.starts_with("android-") || m.code.is_some_and(|c| (1..=i32::MAX as u64).contains(&c)),
        "Missing Android version code"
    );
    Ok(m)
}

pub(super) fn catalog(agent: &ureq::Agent, previews: bool) -> Result<Vec<Release>> {
    let device = if cfg!(target_os = "android") {
        "android"
    } else {
        "desktop"
    };
    let mut list = Vec::new();
    for page in 1..=10 {
        let batch: Vec<Listing> = serde_json::from_slice(&get(
            agent,
            &format!("{API}?per_page=100&page={page}"),
            8 * 1024 * 1024,
        )?)?;
        let done = batch.len() < 100;
        list.extend(batch.into_iter().filter(|item| {
            !item.draft
                && (!item.prerelease || previews)
                && ["manifest.json", "manifest.sig"]
                    .iter()
                    .all(|file| item.assets.iter().any(|a| &a.name == file))
        }));
        if done
            || [device, "server"].iter().all(|component| {
                list.iter()
                    .any(|r| key(&r.tag_name, component, previews).is_some())
            })
        {
            break;
        }
    }
    let der = STANDARD.decode(PUBLIC.lines().nth(1).context("Missing public key")?)?;
    let mut result = vec![];
    for component in [device, "server"] {
        let mut candidates: Vec<_> = list
            .iter()
            .filter_map(|item| key(&item.tag_name, component, previews).map(|k| (k, item)))
            .collect();
        candidates.sort_by_key(|(k, _)| std::cmp::Reverse(*k));
        let mut seen = std::collections::HashSet::new();
        for (_, item) in candidates {
            let tag = &item.tag_name;
            let targets: Vec<_> = if component == "android" {
                vec!["android"]
            } else if component == "desktop" {
                vec![super::target()]
            } else {
                super::TARGETS.to_vec()
            };
            let fresh: Vec<_> = targets
                .into_iter()
                .filter(|t| {
                    !seen.contains(*t)
                        && item.assets.iter().any(|f| {
                            if component == "android" {
                                f.name.ends_with(".apk")
                            } else {
                                f.name.ends_with(&format!("-{t}.tar.gz"))
                            }
                        })
                })
                .collect();
            if fresh.is_empty() {
                continue;
            }
            let bytes = get(agent, &format!("{DOWNLOAD}/{tag}/manifest.json"), 64 * 1024)?;
            let sig = get(agent, &format!("{DOWNLOAD}/{tag}/manifest.sig"), 64)?;
            let mut release = verify(tag, &bytes, &sig, &der[12..])?;
            // Only offer the optional transport if GitHub also lists it.
            if component == "android" {
                release
                    .assets
                    .retain(|a| item.assets.iter().any(|f| f.name == a.name));
            }
            for t in fresh {
                let asset = release.asset(t).context("Missing signed platform asset")?;
                ensure!(
                    item.assets.iter().any(|f| f.name == asset.name),
                    "Missing release download"
                );
                seen.insert(t);
            }
            result.push(release);
        }
    }
    Ok(result)
}

pub(super) fn rex(agent: &ureq::Agent) -> Result<String> {
    let data: serde_json::Value = serde_json::from_slice(&get(agent, REX, 512 * 1024)?)?;
    let version = data["version"].as_str().context("No stable Rex version")?;
    ensure!(
        data["product"] == "rex" && data["channel"] == "stable" && numeric(version).is_some(),
        "Unexpected Rex release"
    );
    Ok(version.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::KeyPair;
    #[test]
    #[ignore = "reads the public GitHub and Rex release catalogs"]
    fn live_discovery() -> Result<()> {
        let agent = http();
        let latest = rex(&agent)?;
        let offers = catalog(&agent, true)?;
        println!(
            "Rex stable {latest}, verified {} platform releases",
            offers.len()
        );
        Ok(())
    }
    #[test]
    fn channels_and_versions() {
        assert!(key("server-v0.10.0", "server", false) > key("server-v0.9.99", "server", false));
        assert!(key("server-v0.10.0-preview.1", "server", false).is_none());
        assert!(key("server-v0.10.0-preview.1", "server", true).is_some());
        assert!(key("server-v0.10.0", "desktop", true).is_none());
        assert!(key("server-v0.10.0/../../", "server", true).is_none());
    }
    #[test]
    fn android_transport_requires_a_smaller_matching_asset() {
        let mut release: Release = serde_json::from_value(serde_json::json!({
            "schema":1,"tag":"android-v1.2.3","commit":"a".repeat(40),"versionCode":10,
            "assets":[{"name":"collie-android-1.2.3-arm64-v8a.apk","bytes":100,"sha256":"b".repeat(64)}]
        })).unwrap();
        assert!(release.compressed_apk().is_none());
        let mut copy = release.assets[0].clone();
        copy.name.push_str(".gz");
        release.assets.push(copy);
        assert!(release.compressed_apk().is_none());
        release.assets[1].bytes = 46;
        assert_eq!(release.compressed_apk().unwrap().bytes, 46);
        assert_eq!(release.asset("android").unwrap().bytes, 100);
        release.assets[1].name = "other.apk.gz".into();
        assert!(release.compressed_apk().is_none());
    }

    #[test]
    fn signature_binds_tag_and_content() {
        let k = signature::Ed25519KeyPair::from_seed_unchecked(&[42; 32]).unwrap();
        let tag = "server-v1.2.3";
        let data=serde_json::to_vec(&serde_json::json!({"schema":1,"tag":tag,"commit":"a".repeat(40),"assets":[{"name":"collie-server-aaaaaaaaaaaa-x86_64-unknown-linux-gnu.tar.gz","bytes":42,"sha256":"b".repeat(64)}]})).unwrap();
        let sig = k.sign(&data);
        let check =
            |tag: &str, data: &[u8]| verify(tag, data, sig.as_ref(), k.public_key().as_ref());
        let release = check(tag, &data).unwrap();
        assert!(release.newer("1.2.2") && !release.newer("1.2.3"));
        assert!(release.asset("x86_64-unknown-linux-gnu").is_some());
        assert!(release.asset("aarch64-apple-darwin").is_none());
        assert!(check("server-v1.2.4", &data).is_err());
        assert!(check(tag, &data[1..]).is_err());
    }
}
