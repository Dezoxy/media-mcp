use std::{
    collections::BTreeMap,
    env,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
};

use reqwest::Url;
use serde::Deserialize;

use crate::probe::{SERVICES, needs_token};

const CONFIG_LIMIT: usize = 64 * 1024;
const TOKEN_LIMIT: usize = 4096;

pub struct Endpoint {
    pub name: String,
    pub url: String,
    pub token: Option<String>,
    pub cloud_prometheus: Option<CloudPrometheus>,
}

pub struct CloudPrometheus {
    pub tenant: String,
    pub expected_targets: u64,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    #[serde(default)]
    integrations: BTreeMap<String, Integration>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Integration {
    #[serde(default)]
    enabled: bool,
    url: Option<String>,
    token_file: Option<PathBuf>,
    api_key_file: Option<PathBuf>,
    cloud_tenant: Option<String>,
    expected_targets: Option<u64>,
}

pub fn load() -> Result<Vec<Endpoint>, &'static str> {
    load_with(|key| match env::var(key) {
        Ok(value) => Ok(Some(value)),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(env::VarError::NotUnicode(_)) => Err("invalid environment configuration"),
    })
}

fn load_with(
    get: impl Fn(&str) -> Result<Option<String>, &'static str>,
) -> Result<Vec<Endpoint>, &'static str> {
    let source = get("MEDIA_MCP_CONFIG")?.map(PathBuf::from);
    let mut settings = match source.as_deref() {
        Some(path) => {
            let contents = read_regular(path, CONFIG_LIMIT, "could not read Media MCP config")?;
            toml::from_str::<Settings>(&contents).map_err(|_| "invalid Media MCP TOML config")?
        }
        None => Settings::default(),
    };

    let mut endpoints = Vec::new();
    for &name in SERVICES {
        let prefix = name.replace('-', "_").to_ascii_uppercase();
        let env_url = get(&format!("{prefix}_URL"))?;
        let env_token = get(&format!("{prefix}_TOKEN"))?;
        let env_token_file = get(&format!("{prefix}_TOKEN_FILE"))?;
        let environment_present =
            env_url.is_some() || env_token.is_some() || env_token_file.is_some();
        let (url, token, cloud_prometheus) = match settings.integrations.remove(name) {
            Some(entry) => {
                if environment_present {
                    return Err("integration is configured in both TOML and the environment");
                }
                if entry.token_file.is_some() && entry.api_key_file.is_some() {
                    return Err("configure only one integration credential file");
                }
                let cloud_prometheus = cloud_settings(name, &entry)?;
                if !entry.enabled {
                    continue;
                }
                let location = entry.token_file.or(entry.api_key_file);
                let token = location
                    .map(|path| {
                        let parent = source
                            .as_deref()
                            .and_then(Path::parent)
                            .unwrap_or(Path::new("."));
                        read_token(&parent.join(path))
                    })
                    .transpose()?;
                (entry.url, token, cloud_prometheus)
            }
            None if environment_present => {
                let token = match (env_token, env_token_file) {
                    (Some(_), Some(_)) => {
                        return Err("configure only one environment credential source");
                    }
                    (token, None) => token,
                    (None, Some(path)) => Some(read_token(Path::new(&path))?),
                };
                (env_url, token, None)
            }
            None => continue,
        };
        let url = url.ok_or("enabled integration needs a URL")?;
        validate_origin(&url)?;
        match &token {
            Some(_)
                if cloud_prometheus.is_none()
                    && !needs_token(name)
                    && !crate::probe::optional_key(name) =>
            {
                return Err("unexpected credential for public check");
            }
            Some(value) => validate_token(value)?,
            None if needs_token(name) => return Err("enabled integration needs a credential"),
            None => {}
        }
        endpoints.push(Endpoint {
            name: name.to_owned(),
            url,
            token,
            cloud_prometheus,
        });
    }
    if !settings.integrations.is_empty() {
        return Err("unknown integration in Media MCP config");
    }
    if endpoints.is_empty() {
        return Err("enable at least one Media MCP integration");
    }
    Ok(endpoints)
}

fn cloud_settings(
    name: &str,
    entry: &Integration,
) -> Result<Option<CloudPrometheus>, &'static str> {
    let invalid = "invalid Grafana Cloud Prometheus configuration";
    let tenant = match (&entry.cloud_tenant, entry.expected_targets) {
        (None, None) => return Ok(None),
        (Some(tenant), Some(_)) if name == "prometheus" => tenant,
        _ => return Err(invalid),
    };
    let expected_targets = entry
        .expected_targets
        .filter(|n| (1..=1000).contains(n))
        .ok_or(invalid)?;
    let url = entry.url.as_deref().ok_or(invalid)?;
    validate_origin(url).map_err(|_| invalid)?;
    let origin = Url::parse(url).map_err(|_| invalid)?;
    if tenant.is_empty()
        || tenant.len() > 20
        || !tenant.bytes().all(|b| b.is_ascii_digit())
        || entry.token_file.is_none()
        || origin.scheme() != "https"
        || origin.port().is_some()
        || !origin
            .host_str()
            .is_some_and(|host| host.starts_with("prometheus-") && host.ends_with(".grafana.net"))
    {
        return Err(invalid);
    }
    Ok(Some(CloudPrometheus {
        tenant: tenant.clone(),
        expected_targets,
    }))
}

pub(crate) fn read_regular(
    path: &Path,
    limit: usize,
    invalid: &'static str,
) -> Result<String, &'static str> {
    let metadata = fs::metadata(path).map_err(|_| invalid)?;
    if !metadata.is_file() || metadata.len() > limit as u64 {
        return Err(invalid);
    }
    let file = File::open(path).map_err(|_| invalid)?;
    if !file.metadata().map_err(|_| invalid)?.is_file() {
        return Err(invalid);
    }
    let mut contents = String::new();
    file.take((limit + 1) as u64)
        .read_to_string(&mut contents)
        .map_err(|_| invalid)?;
    if contents.len() > limit {
        return Err(invalid);
    }
    Ok(contents)
}

pub(crate) fn read_token(path: &Path) -> Result<String, &'static str> {
    let contents = read_regular(
        path,
        TOKEN_LIMIT + 2,
        "could not read integration credential file",
    )?;
    let token = contents
        .strip_suffix("\r\n")
        .or_else(|| contents.strip_suffix('\n'))
        .unwrap_or(&contents);
    validate_token(token)?;
    Ok(token.to_owned())
}

fn validate_token(token: &str) -> Result<(), &'static str> {
    if token.is_empty()
        || token.len() > TOKEN_LIMIT
        || !token.bytes().all(|byte| byte.is_ascii_graphic())
    {
        return Err("invalid integration credential");
    }
    Ok(())
}

pub(crate) fn validate_origin(base: &str) -> Result<(), &'static str> {
    let invalid = "integration URL must be a bare HTTP or HTTPS origin";
    let (_, address) = base.split_once("://").ok_or(invalid)?;
    let address = address.strip_suffix('/').unwrap_or(address);
    if address.is_empty()
        || !base.bytes().all(|byte| byte.is_ascii_graphic())
        || address.contains(['@', '/', '\\', '?', '#'])
    {
        return Err(invalid);
    }
    let origin = Url::parse(base).map_err(|_| invalid)?;
    if !matches!(origin.scheme(), "http" | "https") || origin.host().is_none() {
        return Err(invalid);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        process,
        sync::atomic::{AtomicUsize, Ordering},
    };

    struct Temp(PathBuf);

    impl Temp {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let dir = env::temp_dir().join(format!(
                "media-mcp-config-{}-{}",
                process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn from_env(env: &[(&str, &str)]) -> Result<Vec<Endpoint>, &'static str> {
        load_with(|key| {
            Ok(env
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, val)| (*val).to_owned()))
        })
    }

    #[test]
    fn supports_legacy_flodni_environment() {
        let endpoints = from_env(&[
            ("FLODNI_URL", "http://127.0.0.1:9080"),
            ("FLODNI_TOKEN", "test-token"),
        ])
        .unwrap();
        assert_eq!(endpoints.len(), 1);
        assert_eq!(endpoints[0].name, "flodni");
        assert_eq!(endpoints[0].url, "http://127.0.0.1:9080");
        assert_eq!(endpoints[0].token.as_deref(), Some("test-token"));
        assert!(from_env(&[("FLODNI_URL", "http://127.0.0.1:9080")]).is_err());
    }

    #[test]
    fn loads_toml_and_relative_secret_file() {
        let dir = Temp::new();
        let config_path = dir.0.join("media.toml");
        fs::write(dir.0.join("plex.token"), "plex-token\r\n").unwrap();
        fs::write(&config_path,
            "[integrations.plex]\nenabled = true\nurl = 'https://plex.test'\ntoken_file = 'plex.token'\n[ integrations.flodni ]\nenabled = false\n"
        ).unwrap();
        let endpoints = from_env(&[("MEDIA_MCP_CONFIG", config_path.to_str().unwrap())]).unwrap();
        assert_eq!(endpoints.len(), 1);
        assert_eq!(endpoints[0].token.as_deref(), Some("plex-token"));
        assert!(
            from_env(&[
                ("MEDIA_MCP_CONFIG", config_path.to_str().unwrap()),
                ("PLEX_TOKEN", "ambiguous"),
            ])
            .is_err()
        );
    }

    #[test]
    fn rejects_unknown_integrations_and_inline_credentials() {
        let dir = Temp::new();
        let config_path = dir.0.join("media.toml");
        for text in [
            "[integrations.unknown]\nenabled = false\n",
            "[integrations.plex]\nenabled = true\ntoken = 'secret'\n",
            "[integrations.plex]\nenabled = true\ntoken_file = 'one'\napi_key_file = 'two'\n",
        ] {
            fs::write(&config_path, text).unwrap();
            assert!(from_env(&[("MEDIA_MCP_CONFIG", config_path.to_str().unwrap())]).is_err());
        }
    }

    #[test]
    fn cloud_prometheus_needs_a_grafana_https_origin_and_file_token() {
        let dir = Temp::new();
        let config_path = dir.0.join("media.toml");
        fs::write(dir.0.join("metrics.token"), "synthetic-token\n").unwrap();
        let config = |name, url, tenant, targets, credential: &str| {
            format!(
                "[integrations.{name}]\nenabled = true\nurl = '{url}'\ncloud_tenant = '{tenant}'\nexpected_targets = {targets}\n{credential} = 'metrics.token'\n"
            )
        };
        let load = |content| {
            fs::write(&config_path, content).unwrap();
            from_env(&[("MEDIA_MCP_CONFIG", config_path.to_str().unwrap())])
        };
        let good_host = "https://prometheus-prod-example.grafana.net";
        let endpoints = load(config("prometheus", good_host, "1234", 22, "token_file")).unwrap();
        assert_eq!(endpoints[0].token.as_deref(), Some("synthetic-token"));
        let cloud = endpoints[0].cloud_prometheus.as_ref().unwrap();
        assert_eq!(cloud.tenant, "1234");
        assert_eq!(cloud.expected_targets, 22);
        for bad in [
            config(
                "prometheus",
                "http://prometheus-prod-example.grafana.net",
                "1234",
                22,
                "token_file",
            ),
            config(
                "prometheus",
                "https://prometheus-prod-example.grafana.net:8080",
                "1234",
                22,
                "token_file",
            ),
            config(
                "prometheus",
                "https://prometheus-prod-example.grafana.net/api/prom",
                "1234",
                22,
                "token_file",
            ),
            config(
                "prometheus",
                "https://prometheus-test.grafana.net.example.test",
                "1234",
                22,
                "token_file",
            ),
            config("prometheus", good_host, "1234:other", 22, "token_file"),
            config("prometheus", good_host, "1234", 0, "token_file"),
            config("prometheus", good_host, "1234", 22, "api_key_file"),
            config("loki", good_host, "1234", 22, "token_file"),
            config("prometheus", good_host, "1234", 22, "token_file")
                .replace("expected_targets = 22\n", ""),
        ] {
            assert!(load(bad).is_err());
        }
    }

    #[test]
    fn bounds_file_reads_and_rejects_nonfiles() {
        let dir = Temp::new();
        let path = dir.0.join("credential");
        fs::write(&path, "x".repeat(TOKEN_LIMIT + 3)).unwrap();
        assert!(read_token(&path).is_err());
        assert!(read_token(&dir.0).is_err());
    }

    #[test]
    fn rejects_non_origin_urls() {
        for url in [
            "https://@plex.test",
            "http://name:password@plex.test",
            "https://plex.test/path",
            "https://plex.test?token=secret",
            "https://plex.test/.",
            "file://local",
        ] {
            assert!(validate_origin(url).is_err(), "{url}");
        }
    }
}
