//! EKG / Prometheus metrics scraper for cardano-node sync and version.
//!
//! Also used for Amaru when metrics are exported via OpenTelemetry to a
//! Prometheus-compatible scrape endpoint (collector `:8889/metrics` or similar).

use anyhow::{anyhow, Result};
use regex::Regex;
use std::collections::HashMap;
use std::sync::OnceLock;

#[derive(Debug, Clone)]
pub struct MetricSample {
    pub name: String,
    pub labels: HashMap<String, String>,
    pub value: f64,
}

fn sample_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"^(?P<name>[a-zA-Z_:][a-zA-Z0-9_:]*)(?:\{(?P<labels>[^}]*)\})?\s+(?P<value>[-+]?(?:Inf|NaN|[0-9]*\.?[0-9]+(?:[eE][-+]?[0-9]+)?))",
        )
        .expect("ekg regex")
    })
}

fn label_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"([a-zA-Z_][a-zA-Z0-9_]*)\s*=\s*"([^"]*)""#).expect("label regex")
    })
}

fn parse_labels(raw: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for caps in label_re().captures_iter(raw) {
        out.insert(
            caps.get(1).unwrap().as_str().to_string(),
            caps.get(2).unwrap().as_str().to_string(),
        );
    }
    out
}

pub fn parse_prometheus_text(text: &str) -> Vec<MetricSample> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(caps) = sample_re().captures(line) {
            let name = caps.name("name").unwrap().as_str().to_string();
            let labels = caps
                .name("labels")
                .map(|m| parse_labels(m.as_str()))
                .unwrap_or_default();
            let value_s = caps.name("value").unwrap().as_str();
            let value = match value_s {
                "+Inf" | "Inf" => f64::INFINITY,
                "-Inf" => f64::NEG_INFINITY,
                "NaN" => f64::NAN,
                other => other.parse().unwrap_or(f64::NAN),
            };
            out.push(MetricSample {
                name,
                labels,
                value,
            });
        }
    }
    out
}

/// Prefer Amaru/Haskell build_info labels; else major.minor.patch ints.
pub fn version_from_prometheus_samples(samples: &[MetricSample]) -> Option<String> {
    for s in samples {
        if s.name == "cardano_node_metrics_cardano_build_info" {
            if let Some(version) = s.labels.get("version") {
                if !version.is_empty() {
                    return Some(match s.labels.get("revision") {
                        Some(rev) if !rev.is_empty() => format!("{version} ({rev})"),
                        _ => version.clone(),
                    });
                }
            }
        }
    }
    let mut major = None;
    let mut minor = None;
    let mut patch = None;
    for s in samples {
        match s.name.as_str() {
            "cardano_node_metrics_cardano_version_major_int" => major = Some(s.value as i64),
            "cardano_node_metrics_cardano_version_minor_int" => minor = Some(s.value as i64),
            "cardano_node_metrics_cardano_version_patch_int" => patch = Some(s.value as i64),
            _ => {}
        }
    }
    match (major, minor, patch) {
        (Some(a), Some(b), Some(c)) => Some(format!("{a}.{b}.{c}")),
        _ => None,
    }
}

pub struct EkgClient {
    url: String,
    http: reqwest::Client,
}

impl EkgClient {
    pub fn new(url: impl Into<String>) -> Result<Self> {
        Ok(Self {
            url: url.into(),
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(2))
                .build()?,
        })
    }

    pub async fn fetch(&self) -> Result<Vec<MetricSample>> {
        let resp = self
            .http
            .get(&self.url)
            .send()
            .await
            .map_err(|e| anyhow!("EKG connect failed ({}): {e}", self.url))?;
        if !resp.status().is_success() {
            return Err(anyhow!("EKG HTTP {} for {}", resp.status(), self.url));
        }
        let text = resp.text().await?;
        Ok(parse_prometheus_text(&text))
    }

    pub async fn get(&self, name: &str) -> Result<Option<f64>> {
        for sample in self.fetch().await? {
            if sample.name == name {
                return Ok(Some(sample.value));
            }
        }
        Ok(None)
    }

    pub async fn get_node_version(&self) -> Result<String> {
        let samples = self.fetch().await?;
        version_from_prometheus_samples(&samples)
            .ok_or_else(|| anyhow!("node version metrics missing at {}", self.url))
    }

    pub async fn is_synced(&self, threshold: f64) -> Result<bool> {
        let progress = self
            .get("cardano_node_metrics_blockReplayProgress_real")
            .await?;
        Ok(progress.map(|p| p >= threshold).unwrap_or(false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_sample_line() {
        let text = r#"
# HELP foo
cardano_node_metrics_blockReplayProgress_real 100.0
cardano_node_metrics_cardano_version_major_int 10
"#;
        let samples = parse_prometheus_text(text);
        assert_eq!(samples.len(), 2);
        assert!((samples[0].value - 100.0).abs() < f64::EPSILON);
    }

    #[test]
    fn version_from_build_info_labels() {
        let text = r#"
cardano_node_metrics_cardano_build_info{arch="x86_64",revision="abc123",version="10.11.0"} 1
"#;
        let samples = parse_prometheus_text(text);
        assert_eq!(
            version_from_prometheus_samples(&samples).as_deref(),
            Some("10.11.0 (abc123)")
        );
    }
}
