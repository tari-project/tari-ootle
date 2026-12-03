//   Copyright 2023 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::{fmt, fmt::Display, str::FromStr};

use anyhow::anyhow;
use tari_bor::{Deserialize, Serialize};
use tari_common::{SubConfigPath, configuration::StringList};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct P2pConfig {
    override_from: Option<String>,
    pub enable_mdns: bool,
    pub enable_rendezvous: bool,
    pub listener_port: u16,
    pub reachability_mode: ReachabilityMode,
    pub enable_relay: bool,
}

impl Default for P2pConfig {
    fn default() -> Self {
        Self {
            override_from: None,
            enable_mdns: true,
            enable_rendezvous: false,
            listener_port: 0,
            reachability_mode: ReachabilityMode::default(),
            enable_relay: false,
        }
    }
}

impl SubConfigPath for P2pConfig {
    fn main_key_prefix() -> &'static str {
        "p2p"
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub enum ReachabilityMode {
    #[default]
    Auto,
    Private,
}

impl<'de> serde::Deserialize<'de> for ReachabilityMode {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where D: serde::Deserializer<'de> {
        let s = String::deserialize(deserializer)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

impl From<ReachabilityMode> for tari_networking::ReachabilityMode {
    fn from(mode: ReachabilityMode) -> Self {
        match mode {
            ReachabilityMode::Auto => tari_networking::ReachabilityMode::Auto,
            ReachabilityMode::Private => tari_networking::ReachabilityMode::Private,
        }
    }
}

impl FromStr for ReachabilityMode {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "auto" => Ok(ReachabilityMode::Auto),
            "private" => Ok(ReachabilityMode::Private),
            _ => Err(anyhow!("Invalid reachability mode '{}'", s)),
        }
    }
}

impl Display for ReachabilityMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReachabilityMode::Auto => write!(f, "Auto"),
            ReachabilityMode::Private => write!(f, "Private"),
        }
    }
}

/// Peer seed configuration
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeerSeedsConfig {
    pub override_from: Option<String>,
    /// Peer seed nodes
    pub peer_seeds: StringList,
    /// DNS seeds hosts. The DNS TXT records are queried from these hosts and the resulting peers added to the comms
    /// peer list.
    pub dns_seeds: StringList,
    // TODO
    // #[serde(
    //     deserialize_with = "deserialize_string_or_struct",
    //     serialize_with = "serialize_string"
    // )]
    // /// DNS name server to use for DNS seeds.
    // pub dns_seeds_name_server: DnsNameServer,
    // /// All DNS seed records must pass DNSSEC validation
    // pub dns_seeds_use_dnssec: bool,
}

impl SubConfigPath for PeerSeedsConfig {
    fn main_key_prefix() -> &'static str {
        "p2p.seeds"
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RpcConfig {
    pub max_simultaneous_sessions: usize,
    pub max_sessions_per_client: usize,
}

impl Default for RpcConfig {
    fn default() -> Self {
        Self {
            // TODO: autofiller uses a lot of sessions, once session management is improved we can reduce these
            max_simultaneous_sessions: 1000,
            max_sessions_per_client: 100,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reachability_mode_deserializes_case_insensitively_from_toml_and_config() {
        for (raw, expected) in [
            ("auto", ReachabilityMode::Auto),
            ("Auto", ReachabilityMode::Auto),
            ("AUTO", ReachabilityMode::Auto),
            ("private", ReachabilityMode::Private),
            ("Private", ReachabilityMode::Private),
            ("PRIVATE", ReachabilityMode::Private),
        ] {
            let toml_str = format!(
                "enable_mdns = true\n\
                 enable_rendezvous = false\n\
                 listener_port = 0\n\
                 reachability_mode = \"{raw}\"\n\
                 enable_relay = false\n"
            );
            let parsed: P2pConfig = toml::from_str(&toml_str).unwrap_or_else(|e| panic!("{raw}: {e}"));
            assert_eq!(parsed.reachability_mode, expected, "toml {raw}");

            let cfg = config::Config::builder()
                .add_source(config::File::from_str(&toml_str, config::FileFormat::Toml))
                .build()
                .unwrap();
            let from_cfg: P2pConfig = cfg.try_deserialize().unwrap_or_else(|e| panic!("config {raw}: {e}"));
            assert_eq!(from_cfg.reachability_mode, expected, "config {raw}");
        }

        let invalid = "enable_mdns = true\n\
                       enable_rendezvous = false\n\
                       listener_port = 0\n\
                       reachability_mode = \"public\"\n\
                       enable_relay = false\n";
        assert!(toml::from_str::<P2pConfig>(invalid).is_err());
        assert_eq!(serde_json::to_string(&ReachabilityMode::Auto).unwrap(), "\"Auto\"");
        assert_eq!(
            serde_json::to_string(&ReachabilityMode::Private).unwrap(),
            "\"Private\""
        );
    }
}
