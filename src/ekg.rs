//! EKG / Prometheus metrics scraper for cardano-node sync and version.

use anyhow::{anyhow, Result};
use regex::Regex;
use std::sync::OnceLock;

#[derive(Debug, Clone)]
pub struct MetricSample {
    pub name: String,
    pub value: f64,
}

fn sample_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"^(?P<name>[a-zA-Z_:][a-zA-Z0-9_:]*)(?:\{[^}]*\})?\s+(?P<value>[-+]?(?:Inf|NaN|[0-9]*\.?[0-9]+(?:[eE][-+]?[0-9]+)?))",
        )
        .expect("ekg regex")
    })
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
            let value_s = caps.name("value").unwrap().as_str();
            let value = match value_s {
                "+Inf" | "Inf" => f64::INFINITY,
                "-Inf" => f64::NEG_INFINITY,
                "NaN" => f64::NAN,
                other => other.parse().unwrap_or(f64::NAN),
            };
            out.push(MetricSample { name, value });
        }
    }
    out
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
            (Some(a), Some(b), Some(c)) => Ok(format!("{a}.{b}.{c}")),
            _ => Err(anyhow!("EKG node version metrics missing at {}", self.url)),
        }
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
}
