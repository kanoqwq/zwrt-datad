//! Lightweight AdGuard Home-compatible DNS adblock & anti-bypass engine.
//!
//! Architecture & hardware-offload safety:
//! - DNS filtering is performed purely by the existing `dnsmasq` instance via
//!   `conf-dir=/tmp/dnsmasq.d` (`zwrt-adblock.conf`) + `addn-hosts`
//!   (`/tmp/zwrt-adblock.hosts`). Normal TCP/UDP data streams stay untouched on
//!   Qualcomm IPA hardware offload (`ipacm`).
//! - Anti-bypass rules (`block_dot`, `block_doh`, `intercept_dns`) live in
//!   dedicated chains (`ZWRT_ADBLOCK_FWD`, `ZWRT_ADBLOCK_NAT`) and narrow
//!   `ipset`s (`zwrt_doh_v4` / `zwrt_doh_v6`), only matching port 53, port 853,
//!   or ~30 known public DoH Anycast IPs on port 443. Normal HTTPS traffic is
//!   never redirected or inspected in user space.
//! - Pre-flight validation (`dnsmasq --test`) runs before reloading/restarting
//!   `dnsmasq`; failed writes roll back cleanly.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const STORE_FILENAME: &str = "adblock-config.json";
const SUBS_DIRNAME: &str = "adblock-subs";
const RUNTIME_CONF_PATH: &str = "/tmp/dnsmasq.d/zwrt-adblock.conf";
const RUNTIME_HOSTS_PATH: &str = "/tmp/zwrt-adblock.hosts";
const DNSMASQ_MAIN_CONF: &str = "/tmp/dnsmasq.conf";
const DNSMASQ_CONF_DIR: &str = "/tmp/dnsmasq.d";
const RADVD_CONF_PATH: &str = "/tmp/radvd-zte.conf";
const DHCP6S_CONF_PATH: &str = "/tmp/dhcp6s-zte.conf";
const LAN_IFACE: &str = "bridge0";

const FWD_CHAIN: &str = "ZWRT_ADBLOCK_FWD";
const NAT_CHAIN: &str = "ZWRT_ADBLOCK_NAT";
const DOH_SET_V4: &str = "zwrt_doh_v4";
const DOH_SET_V6: &str = "zwrt_doh_v6";

pub const MAX_CUSTOM_RULES_BYTES: usize = 256 * 1024;
pub const MAX_SUBSCRIPTIONS: usize = 8;
pub const MAX_SUB_DOWNLOAD_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_TOTAL_RULES: usize = 120_000;

/// Dedicated encrypted DNS ports blocked when `block_dot` is enabled:
/// - 853: DoT (TCP) & DoQ (UDP, RFC 9250)
/// - 784: DoQ legacy draft (UDP)
/// - 8853: DoQ alternate port (UDP/TCP)
/// - 5443: DNSCrypt dedicated port (UDP/TCP)
/// (Never touches 5353 mDNS LAN discovery.)
const DEDICATED_ENC_DNS_PORTS: &str = "853,784,8853,5443";

/// Standard DDR, DoH canary, ODoH, and major public DoH/DoH3/DoQ resolver hostnames
/// blocked when `block_doh` is enabled (unless explicitly allowed by a user `@@||...^` rule).
const BUILTIN_DOH_DOMAINS: &[&str] = &[
    // RFC 9462 DDR (Discovery of Designated Resolvers — prevents OS/browser auto-upgrade)
    "_dns.resolver.arpa",
    // Browser / OS DoH & Private Relay canaries
    "use-application-dns.net",
    "mask.icloud.com",
    "mask-h2.icloud.com",
    "doh.dns.apple.com",
    "doh.dns.apple.com.v.aaplimg.com",
    // Google
    "dns.google",
    "dns.google.com",
    "dns64.dns.google",
    // Cloudflare (DoH / DoH3 / DoQ / ODoH)
    "cloudflare-dns.com",
    "mozilla.cloudflare-dns.com",
    "security.cloudflare-dns.com",
    "family.cloudflare-dns.com",
    "chrome.cloudflare-dns.com",
    "odoh.cloudflare-dns.com",
    "dns.cloudflare.com",
    "one.one.one.one",
    // AliDNS & DNSPod / Tencent & 360 & ByteDance
    "dns.alidns.com",
    "doh.pub",
    "dot.pub",
    "dns.pub",
    "sm2.doh.pub",
    "doh.360.cn",
    "dot.360.cn",
    "doh.bytedance.com",
    "dns.bytedance.com",
    // Quad9
    "dns.quad9.net",
    "dns9.quad9.net",
    "dns10.quad9.net",
    "dns11.quad9.net",
    // OpenDNS / Cisco Umbrella
    "doh.opendns.com",
    "dns.opendns.com",
    "doh.familyshield.opendns.com",
    "doh.umbrella.com",
    "dns.umbrella.com",
    // AdGuard DNS (DoH / DoT / DoQ)
    "dns.adguard.com",
    "dns.adguard-dns.com",
    "family.adguard-dns.com",
    "unfiltered.adguard-dns.com",
    // NextDNS / Mullvad / ControlD / CleanBrowsing / DNS.SB / RethinkDNS / TWNIC
    "dns.nextdns.io",
    "steering.nextdns.io",
    "dns.mullvad.net",
    "doh.mullvad.net",
    "freedns.controld.com",
    "dns.control-d.com",
    "doh.cleanbrowsing.org",
    "doh.dns.sb",
    "dns.sb",
    "doh.sb",
    "sky.rethinkdns.com",
    "dns.twnic.tw",
];

/// Known dedicated public DoH / DoH3 / DoQ-443 / ODoH IPv4 addresses & CIDRs (safe to reject on :443).
const BUILTIN_DOH_V4: &[&str] = &[
    // Google
    "8.8.8.8",
    "8.8.4.4",
    // Cloudflare
    "1.1.1.1",
    "1.0.0.1",
    "1.1.1.2",
    "1.0.0.2",
    "1.1.1.3",
    "1.0.0.3",
    // AliDNS
    "223.5.5.5",
    "223.6.6.6",
    // DNSPod / Tencent
    "119.29.29.29",
    "119.28.28.28",
    "1.12.12.12",
    "120.53.53.53",
    // Quad9
    "9.9.9.9",
    "149.112.112.112",
    "9.9.9.10",
    "149.112.112.10",
    "9.9.9.11",
    "149.112.112.11",
    // AdGuard DNS
    "94.140.14.14",
    "94.140.15.15",
    "94.140.14.15",
    "94.140.15.16",
    "94.140.14.140",
    "94.140.14.141",
    // OpenDNS / Umbrella
    "208.67.222.222",
    "208.67.220.220",
    "208.67.222.123",
    "208.67.220.123",
    // DNS.SB
    "185.222.222.222",
    "45.11.45.11",
    // NextDNS
    "45.90.28.0/24",
    "45.90.30.0/24",
    // Mullvad DNS
    "194.242.2.2",
    "194.242.2.3",
    "194.242.2.4",
    "194.242.2.5",
    "194.242.2.6",
    "194.242.2.9",
    // ControlD
    "76.76.2.0/24",
    "76.76.10.0/24",
    // CleanBrowsing
    "185.228.168.0/24",
    "185.228.169.0/24",
    // 360 DoH
    "101.226.4.6",
    "218.30.118.6",
    "123.125.81.6",
    "140.207.198.6",
    // TWNIC Quad101
    "101.101.101.101",
    "101.102.103.104",
];

/// Known dedicated public DoH / DoH3 / DoQ-443 / ODoH IPv6 addresses & CIDRs (safe to reject on :443).
const BUILTIN_DOH_V6: &[&str] = &[
    // Google
    "2001:4860:4860::8888",
    "2001:4860:4860::8844",
    "2001:4860:4860::6464",
    "2001:4860:4860::64",
    // Cloudflare
    "2606:4700:4700::1111",
    "2606:4700:4700::1001",
    "2606:4700:4700::1112",
    "2606:4700:4700::1002",
    "2606:4700:4700::1113",
    "2606:4700:4700::1003",
    "2606:4700:4700::64",
    "2606:4700:4700::6400",
    // AliDNS
    "2400:3200::1",
    "2400:3200:baba::1",
    // DNSPod
    "2402:4e00::",
    "2402:4e00:1::",
    // Quad9
    "2620:fe::fe",
    "2620:fe::9",
    "2620:fe::10",
    "2620:fe::11",
    // AdGuard DNS
    "2a10:50c0::ad1:ff",
    "2a10:50c0::ad2:ff",
    "2a10:50c0::bad1:ff",
    "2a10:50c0::bad2:ff",
    "2a10:50c0::1:ff",
    "2a10:50c0::2:ff",
    // OpenDNS
    "2620:119:35::35",
    "2620:119:53::53",
    "2620:119:35::123",
    "2620:119:53::123",
    // DNS.SB
    "2a09::",
    "2a11::",
    // NextDNS
    "2a07:a8c0::/48",
    "2a07:a8c1::/48",
    // Mullvad DNS
    "2a07:e340::2",
    "2a07:e340::3",
    "2a07:e340::4",
    "2a07:e340::5",
    "2a07:e340::6",
    "2a07:e340::9",
    // ControlD
    "2606:1a40::/48",
    "2606:1a40:1::/48",
    // CleanBrowsing
    "2a0d:2a00:1::/48",
    "2a0d:2a00:2::/48",
    // TWNIC Quad101
    "2001:de4::101",
    "2001:de4::102",
];

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Subscription {
    pub id: String,
    pub name: String,
    pub url: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub rule_count: usize,
    #[serde(default)]
    pub updated_at: i64,
    #[serde(default)]
    pub last_error: String,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct Config {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub block_dot: bool,
    #[serde(default)]
    pub block_doh: bool,
    #[serde(default)]
    pub intercept_dns: bool,
    #[serde(default)]
    pub custom_rules: String,
    #[serde(default)]
    pub subscriptions: Vec<Subscription>,
}

#[derive(Clone, Debug, Default)]
pub struct Compiled {
    /// Wildcard domain blocks (`||domain^` -> `address=/domain/`).
    pub block_wildcards: BTreeSet<String>,
    /// Exact single-domain blocks (`0.0.0.0 domain` or bare `domain` -> `addn-hosts`).
    pub block_exact: BTreeSet<String>,
    /// Explicit allowlist (`@@||domain^` -> `server=/domain/#` + strips exact/wildcard matches).
    pub allow_domains: BTreeSet<String>,
    /// Custom IP mappings (`192.168.0.10 nas.local` -> `addn-hosts`).
    pub custom_hosts: BTreeMap<String, Vec<IpAddr>>,
    /// Non-fatal parse warnings (unsupported modifiers, invalid lines, truncation).
    pub warnings: Vec<String>,
    pub truncated: bool,
}

impl Compiled {
    pub fn total_blocked(&self) -> usize {
        self.block_wildcards.len() + self.block_exact.len()
    }

    /// Test how a queried domain is handled by the compiled rules.
    pub fn check_domain(&self, raw: &str) -> Value {
        let Some(domain) = normalize_domain(raw) else {
            return json!({"valid": false, "action": "invalid", "domain": raw.trim()});
        };
        if let Some(ips) = self.custom_hosts.get(&domain) {
            let ip_list: Vec<String> = ips.iter().map(ToString::to_string).collect();
            return json!({
                "valid": true,
                "domain": domain,
                "action": "mapped",
                "matched": domain,
                "ips": ip_list,
            });
        }
        if let Some(allowed) = deepest_match(&domain, &self.allow_domains) {
            // Check whether a MORE specific wildcard/exact block overrides a broader allow,
            // otherwise allow wins (matching AGH + dnsmasq longest-suffix precedence).
            let blocked_wild = deepest_match(&domain, &self.block_wildcards);
            let more_specific_block = blocked_wild
                .as_ref()
                .is_some_and(|b| b.len() > allowed.len());
            if !more_specific_block {
                return json!({
                    "valid": true,
                    "domain": domain,
                    "action": "allowed",
                    "matched": format!("@@||{allowed}^"),
                });
            }
        }
        if self.block_exact.contains(&domain) {
            return json!({
                "valid": true,
                "domain": domain,
                "action": "blocked",
                "matched": format!("0.0.0.0 {domain}"),
            });
        }
        if let Some(blocked) = deepest_match(&domain, &self.block_wildcards) {
            return json!({
                "valid": true,
                "domain": domain,
                "action": "blocked",
                "matched": format!("||{blocked}^"),
            });
        }
        json!({
            "valid": true,
            "domain": domain,
            "action": "passthrough",
            "matched": Value::Null,
        })
    }

    pub fn render_dnsmasq_conf(&self, hosts_path: &str, include_hosts: bool) -> String {
        let mut out = String::new();
        out.push_str("# Managed by zwrt-datad adblock. Do not edit manually.\n");
        if include_hosts {
            out.push_str("addn-hosts=");
            out.push_str(hosts_path);
            out.push('\n');
        }
        for d in &self.block_wildcards {
            out.push_str("address=/");
            out.push_str(d);
            out.push_str("/\n");
        }
        for d in &self.allow_domains {
            // In dnsmasq, `server=/sub.example.com/#` overrides a parent
            // `address=/example.com/` and forwards to the standard upstream servers.
            if has_ancestor_in(d, &self.block_wildcards) {
                out.push_str("server=/");
                out.push_str(d);
                out.push_str("/#\n");
            }
        }
        out
    }

    pub fn render_hosts_file(&self) -> String {
        let mut out = String::new();
        for (domain, ips) in &self.custom_hosts {
            for ip in ips {
                out.push_str(&ip.to_string());
                out.push(' ');
                out.push_str(domain);
                out.push('\n');
            }
        }
        for domain in &self.block_exact {
            out.push_str("0.0.0.0 ");
            out.push_str(domain);
            out.push('\n');
            out.push_str(":: ");
            out.push_str(domain);
            out.push('\n');
        }
        out
    }
}

pub fn normalize_domain(raw: &str) -> Option<String> {
    let s = raw.trim().trim_end_matches('.').to_ascii_lowercase();
    if s.is_empty() || s.len() > 253 || !s.contains('.') {
        return None;
    }
    if s.parse::<IpAddr>().is_ok() {
        return None;
    }
    for label in s.split('.') {
        if label.is_empty() || label.len() > 63 {
            return None;
        }
        if label.starts_with('-') || label.ends_with('-') {
            return None;
        }
        if !label
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
        {
            return None;
        }
    }
    Some(s)
}

fn deepest_match(domain: &str, set: &BTreeSet<String>) -> Option<String> {
    let mut cur = domain;
    loop {
        if set.contains(cur) {
            return Some(cur.to_owned());
        }
        match cur.split_once('.') {
            Some((_, rest)) => cur = rest,
            None => return None,
        }
    }
}

fn has_ancestor_in(domain: &str, set: &BTreeSet<String>) -> bool {
    deepest_match(domain, set).is_some()
}

fn is_zero_block_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4 == Ipv4Addr::UNSPECIFIED || v4 == Ipv4Addr::LOCALHOST,
        IpAddr::V6(v6) => v6 == Ipv6Addr::UNSPECIFIED || v6 == Ipv6Addr::LOCALHOST,
    }
}

#[derive(Debug, PartialEq, Eq)]
enum ParsedLine {
    Empty,
    Allow(String),
    BlockWildcard(String),
    BlockExact(String),
    CustomHost(IpAddr, Vec<String>),
    Unsupported(String),
}

fn strip_agh_modifiers(rest: &str) -> Result<&str, &'static str> {
    let Some((head, mods)) = rest.split_once('$') else {
        return Ok(rest);
    };
    // Accept harmless/DNS-compatible modifiers; reject per-client/regex/rewrite modifiers
    // that dnsmasq cannot enforce accurately so users get honest warnings.
    for m in mods.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let lower = m.to_ascii_lowercase();
        let ok = matches!(
            lower.as_str(),
            "important"
                | "third-party"
                | "3p"
                | "all"
                | "document"
                | "doc"
                | "popup"
                | "image"
                | "script"
                | "xmlhttprequest"
                | "xhr"
                | "subdocument"
                | "ping"
                | "websocket"
                | "other"
                | "empty"
                | "badfilter"
        );
        if !ok {
            return Err("unsupported_modifier");
        }
    }
    Ok(head)
}

fn parse_rule_line(raw: &str) -> ParsedLine {
    let line = raw.trim();
    if line.is_empty() || line.starts_with('!') || line.starts_with('[') {
        return ParsedLine::Empty;
    }
    // AGH cosmetic / HTML / regex rules are not DNS rules; warn in custom rules, ignore in subs.
    // Check before `#` comment handling so `##.ad-banner` isn't mistaken for a hosts comment,
    // while keeping `# comment` and `## Section Header` treated as comments.
    let starts_cosmetic = line
        .strip_prefix("##")
        .or_else(|| line.strip_prefix("#@#"))
        .or_else(|| line.strip_prefix("#?#"))
        .is_some_and(|rest| !rest.is_empty() && !rest.starts_with(char::is_whitespace));
    if starts_cosmetic
        || (!line.starts_with('#')
            && (line.contains("##") || line.contains("#@#") || line.contains("#?#")))
        || (line.starts_with('/') && line.ends_with('/') && line.len() > 2)
    {
        return ParsedLine::Unsupported("non-DNS filter syntax".into());
    }
    if line.starts_with('#') {
        return ParsedLine::Empty;
    }

    // 1. Whitelist: `@@||domain.com^` or `@@domain.com`
    if let Some(rest) = line.strip_prefix("@@") {
        let Ok(head) = strip_agh_modifiers(rest) else {
            return ParsedLine::Unsupported(line.chars().take(60).collect());
        };
        let dom = head
            .trim()
            .trim_start_matches("||")
            .trim_start_matches("*.")
            .trim_end_matches('^')
            .trim_end_matches('/');
        if dom.contains('/') || dom.contains('*') {
            return ParsedLine::Unsupported(line.chars().take(60).collect());
        }
        return match normalize_domain(dom) {
            Some(d) => ParsedLine::Allow(d),
            None => ParsedLine::Unsupported(line.chars().take(60).collect()),
        };
    }

    // 2. Wildcard domain block: `||domain.com^` or `*.domain.com`
    if line.starts_with("||") || line.starts_with("*.") {
        let Ok(head) = strip_agh_modifiers(line) else {
            return ParsedLine::Unsupported(line.chars().take(60).collect());
        };
        let dom = head
            .trim()
            .trim_start_matches("||")
            .trim_start_matches("*.")
            .trim_end_matches('^')
            .trim_end_matches('/');
        if dom.contains('/') || dom.contains('*') {
            return ParsedLine::Unsupported(line.chars().take(60).collect());
        }
        return match normalize_domain(dom) {
            Some(d) => ParsedLine::BlockWildcard(d),
            None => ParsedLine::Unsupported(line.chars().take(60).collect()),
        };
    }

    // 3. Hosts format (`0.0.0.0 ad.example.com` / `192.168.0.10 nas.local`) or bare domain
    let no_comment = line.split('#').next().unwrap_or("").trim();
    if no_comment.is_empty() {
        return ParsedLine::Empty;
    }
    let tokens: Vec<&str> = no_comment.split_whitespace().collect();
    if tokens.is_empty() {
        return ParsedLine::Empty;
    }
    if let Ok(ip) = tokens[0].parse::<IpAddr>() {
        if tokens.len() < 2 {
            return ParsedLine::Unsupported(line.chars().take(60).collect());
        }
        let mut domains = Vec::new();
        for tok in &tokens[1..] {
            if let Some(d) = normalize_domain(tok)
                && d != "localhost"
                && d != "localhost.localdomain"
                && d != "broadcasthost"
            {
                domains.push(d);
            }
        }
        if domains.is_empty() {
            return ParsedLine::Empty;
        }
        if is_zero_block_ip(ip) {
            // Single-domain or multi-domain hosts block line: handled by caller if multiple
            if domains.len() == 1 {
                return ParsedLine::BlockExact(domains.remove(0));
            }
            return ParsedLine::CustomHost(IpAddr::V4(Ipv4Addr::UNSPECIFIED), domains);
        }
        return ParsedLine::CustomHost(ip, domains);
    }

    // 4. Bare domain (`ad.example.com` or `ad.example.com^`)
    if tokens.len() == 1 {
        let Ok(head) = strip_agh_modifiers(tokens[0]) else {
            return ParsedLine::Unsupported(line.chars().take(60).collect());
        };
        let dom = head.trim().trim_end_matches('^');
        if let Some(d) = normalize_domain(dom) {
            return ParsedLine::BlockExact(d);
        }
    }

    ParsedLine::Unsupported(line.chars().take(60).collect())
}

fn ingest_text(
    text: &str,
    out: &mut Compiled,
    record_warnings: bool,
    source_label: &str,
) -> usize {
    let mut added = 0usize;
    let mut bad_count = 0usize;
    for (idx, raw) in text.lines().enumerate() {
        match parse_rule_line(raw) {
            ParsedLine::Empty => {}
            ParsedLine::Allow(d) => {
                if out.allow_domains.insert(d) {
                    added += 1;
                }
            }
            ParsedLine::BlockWildcard(d) => {
                if out.total_blocked() >= MAX_TOTAL_RULES {
                    out.truncated = true;
                    break;
                }
                if out.block_wildcards.insert(d) {
                    added += 1;
                }
            }
            ParsedLine::BlockExact(d) => {
                if out.total_blocked() >= MAX_TOTAL_RULES {
                    out.truncated = true;
                    break;
                }
                if out.block_exact.insert(d) {
                    added += 1;
                }
            }
            ParsedLine::CustomHost(ip, domains) => {
                if is_zero_block_ip(ip) {
                    for d in domains {
                        if out.total_blocked() >= MAX_TOTAL_RULES {
                            out.truncated = true;
                            break;
                        }
                        if out.block_exact.insert(d) {
                            added += 1;
                        }
                    }
                } else {
                    for d in domains {
                        let entry = out.custom_hosts.entry(d).or_default();
                        if !entry.contains(&ip) {
                            entry.push(ip);
                            added += 1;
                        }
                    }
                }
            }
            ParsedLine::Unsupported(sample) => {
                bad_count += 1;
                if record_warnings && out.warnings.len() < 8 {
                    out.warnings.push(format!(
                        "{source_label} 第 {} 行不支持并已跳过: {sample}",
                        idx + 1
                    ));
                }
            }
        }
    }
    if record_warnings && bad_count > 8 {
        out.warnings
            .push(format!("{source_label} 另有 {} 行已跳过", bad_count - 8));
    }
    added
}

pub fn compile_all(
    cfg: &Config,
    subscription_texts: &[(String, String)],
) -> Compiled {
    let mut out = Compiled::default();
    if cfg.block_doh {
        for &d in BUILTIN_DOH_DOMAINS {
            out.block_wildcards.insert(d.to_owned());
        }
    }
    for (name, text) in subscription_texts {
        ingest_text(text, &mut out, false, name);
        if out.truncated {
            break;
        }
    }
    ingest_text(&cfg.custom_rules, &mut out, true, "自定义规则");

    // Apply allowlist: remove exact blocks covered by allow_domains, and remove
    // wildcard blocks that are equal to an allowed domain.
    let allows = out.allow_domains.clone();
    out.block_wildcards.retain(|d| !allows.contains(d));
    out.block_exact.retain(|d| {
        if out.custom_hosts.contains_key(d) {
            return false;
        }
        // If allowed at same or deeper specificity than any wildcard block, drop exact block.
        if let Some(a) = deepest_match(d, &allows) {
            let b = deepest_match(d, &out.block_wildcards);
            if !b.is_some_and(|bw| bw.len() > a.len()) {
                return false;
            }
        }
        // Deduplicate exact entries already covered by a wildcard block.
        !has_ancestor_in(d, &out.block_wildcards)
    });

    // Deduplicate redundant wildcard subdomains when parent is already wildcard-blocked
    // (unless an intermediate allowlist entry exists between them).
    let wild_snapshot = out.block_wildcards.clone();
    out.block_wildcards.retain(|d| {
        let mut parent = d.split_once('.').map(|(_, r)| r);
        while let Some(p) = parent {
            if allows.contains(p) {
                return true; // keep specific block below an allowed parent
            }
            if wild_snapshot.contains(p) {
                return false; // covered by parent wildcard
            }
            parent = p.split_once('.').map(|(_, r)| r);
        }
        true
    });

    if out.truncated {
        out.warnings.push(format!(
            "规则总数超过上限 ({MAX_TOTAL_RULES})，超出部分已截断以保护路由器内存"
        ));
    }
    out
}

pub fn count_rules_in_text(text: &str) -> usize {
    let mut tmp = Compiled::default();
    ingest_text(text, &mut tmp, false, "sub")
}

pub fn sanitize_sub_id(raw: &str) -> Option<String> {
    let clean: String = raw
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(32)
        .collect();
    if clean.is_empty() { None } else { Some(clean) }
}

pub fn validate_sub_url(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 512 {
        return Err("订阅链接长度无效");
    }
    let parsed = reqwest::Url::parse(trimmed).map_err(|_| "订阅链接格式无效")?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("订阅链接仅支持 http:// 或 https://");
    }
    let Some(host) = parsed.host_str() else {
        return Err("订阅链接缺少主机名");
    };
    let lower = host.to_ascii_lowercase();
    if lower == "localhost" || lower.ends_with(".local") {
        return Err("不允许订阅本机地址");
    }
    if let Ok(ip) = host.trim_matches(['[', ']']).parse::<IpAddr>() {
        let forbidden = match ip {
            IpAddr::V4(v4) => {
                v4.is_loopback()
                    || v4.is_link_local()
                    || v4.is_unspecified()
                    || v4.is_multicast()
            }
            IpAddr::V6(v6) => {
                v6.is_loopback()
                    || v6.is_unspecified()
                    || v6.is_multicast()
                    || (v6.segments()[0] & 0xffc0) == 0xfe80
            }
        };
        if forbidden {
            return Err("不允许订阅本机或链路本地地址");
        }
    }
    Ok(trimmed.to_owned())
}

fn conf_dir_value_matches(val: &str, target_dir: &str) -> bool {
    let target = target_dir.trim_end_matches('/');
    let mut parts = val.split(',');
    let Some(dir_part) = parts.next() else {
        return false;
    };
    if dir_part.trim().trim_end_matches('/') != target {
        return false;
    }
    let filters: Vec<&str> = parts.map(str::trim).filter(|s| !s.is_empty()).collect();
    if filters.is_empty() {
        return true;
    }
    let has_include_glob = filters.iter().any(|f| f.starts_with('*'));
    if has_include_glob {
        filters.iter().any(|f| *f == "*.conf" || *f == "*")
    } else {
        !filters.iter().any(|f| *f == ".conf")
    }
}

fn conf_has_dir(text: &str, target_dir: &str) -> bool {
    text.lines().any(|line| {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            return false;
        }
        let Some((key, val)) = trimmed.split_once('=') else {
            return false;
        };
        key.trim() == "conf-dir" && conf_dir_value_matches(val.trim(), target_dir)
    })
}

fn append_conf_dir_line(orig: &str, target_dir: &str) -> String {
    if conf_has_dir(orig, target_dir) {
        return orig.to_owned();
    }
    let mut out = orig.to_owned();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(&format!("conf-dir={target_dir}\n"));
    out
}

fn extract_conf_file_from_args(args: &[String]) -> Option<String> {
    let mut i = 1;
    while i < args.len() {
        let arg = &args[i];
        if arg == "-C" || arg == "--conf-file" {
            if let Some(next) = args.get(i + 1)
                && !next.is_empty()
                && next != "-"
            {
                return Some(next.clone());
            }
            i += 2;
            continue;
        }
        if let Some(rest) = arg.strip_prefix("--conf-file=") {
            if !rest.is_empty() && rest != "-" {
                return Some(rest.to_owned());
            }
        } else if let Some(rest) = arg.strip_prefix("-C") {
            if !rest.is_empty() && rest != "-" {
                return Some(rest.to_owned());
            }
        }
        i += 1;
    }
    None
}

fn argv_has_conf_dir(args: &[String], target_dir: &str) -> bool {
    let mut i = 1;
    while i < args.len() {
        let arg = &args[i];
        if arg == "-7" || arg == "--conf-dir" {
            if let Some(next) = args.get(i + 1)
                && conf_dir_value_matches(next, target_dir)
            {
                return true;
            }
            i += 2;
            continue;
        }
        if let Some(rest) = arg.strip_prefix("--conf-dir=") {
            if conf_dir_value_matches(rest, target_dir) {
                return true;
            }
        } else if let Some(rest) = arg.strip_prefix("-7") {
            if conf_dir_value_matches(rest, target_dir) {
                return true;
            }
        }
        i += 1;
    }
    false
}

fn detect_dnsmasq_conf_path() -> Option<PathBuf> {
    if let Some((_, _, args)) = find_main_dnsmasq()
        && let Some(conf) = extract_conf_file_from_args(&args)
        && Path::new(&conf).is_file()
    {
        return Some(PathBuf::from(conf));
    }
    if Path::new(DNSMASQ_MAIN_CONF).is_file() {
        return Some(PathBuf::from(DNSMASQ_MAIN_CONF));
    }
    None
}

fn dnsmasq_binary_exists() -> bool {
    Path::new("/usr/bin/dnsmasq").exists()
        || Path::new("/usr/sbin/dnsmasq").exists()
        || find_main_dnsmasq().is_some()
}

pub(crate) fn dnsmasq_conf_dir_active() -> bool {
    if !Path::new(DNSMASQ_CONF_DIR).is_dir() {
        return false;
    }
    if let Some((_, _, args)) = find_main_dnsmasq()
        && argv_has_conf_dir(&args, DNSMASQ_CONF_DIR)
    {
        return true;
    }
    let Some(conf_path) = detect_dnsmasq_conf_path() else {
        return false;
    };
    fs::read_to_string(&conf_path)
        .map(|text| conf_has_dir(&text, DNSMASQ_CONF_DIR))
        .unwrap_or(false)
}

pub fn dnsmasq_supported() -> bool {
    if !dnsmasq_binary_exists() {
        return false;
    }
    if dnsmasq_conf_dir_active() {
        return true;
    }
    if let Some(conf_path) = detect_dnsmasq_conf_path()
        && fs::OpenOptions::new().append(true).open(&conf_path).is_ok()
    {
        return true;
    }
    find_main_dnsmasq().is_some()
}

/// Ensure `/tmp/dnsmasq.d` exists and the active dnsmasq config includes
/// `conf-dir=/tmp/dnsmasq.d` (falling back to `--conf-dir=/tmp/dnsmasq.d` on
/// restart argv if the main config file is read-only or absent).
/// Returns `Ok(true)` when the config or launch mode changed and dnsmasq MUST
/// be restarted (rather than only SIGHUP'd) to pick up `conf-dir`.
pub(crate) fn ensure_dnsmasq_conf_dir() -> Result<bool, String> {
    fs::create_dir_all(DNSMASQ_CONF_DIR)
        .map_err(|e| format!("创建 {DNSMASQ_CONF_DIR} 失败: {e}"))?;
    let _ = fs::set_permissions(DNSMASQ_CONF_DIR, fs::Permissions::from_mode(0o755));

    let running = find_main_dnsmasq();
    if let Some((_, _, ref args)) = running
        && argv_has_conf_dir(args, DNSMASQ_CONF_DIR)
    {
        return Ok(false);
    }

    if let Some(conf_path) = detect_dnsmasq_conf_path() {
        let orig_bytes =
            fs::read(&conf_path).map_err(|e| format!("读取 {} 失败: {e}", conf_path.display()))?;
        let orig_text = String::from_utf8_lossy(&orig_bytes);
        if conf_has_dir(&orig_text, DNSMASQ_CONF_DIR) {
            return Ok(false);
        }
        let updated = append_conf_dir_line(&orig_text, DNSMASQ_CONF_DIR);
        let mode = fs::metadata(&conf_path)
            .map(|m| m.permissions().mode() & 0o777)
            .unwrap_or(0o644);
        match write_atomic_mode(&conf_path, updated.as_bytes(), mode) {
            Ok(()) => {
                if let Err(err) = test_dnsmasq_config_path(&conf_path, false) {
                    let _ = write_atomic_mode(&conf_path, &orig_bytes, mode);
                    return Err(err);
                }
                return Ok(true);
            }
            Err(write_err) => {
                if running.is_some() {
                    // Main config file may live on read-only squashfs; restart
                    // will attach `--conf-dir=/tmp/dnsmasq.d` on argv instead.
                    return Ok(true);
                }
                return Err(format!(
                    "写入 {} 添加 conf-dir 失败: {write_err}",
                    conf_path.display()
                ));
            }
        }
    }

    if running.is_some() {
        return Ok(true);
    }
    Err("未检测到可用的 dnsmasq 配置文件".into())
}

fn write_atomic_mode(path: &Path, content: &[u8], mode: u32) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create dir failed: {e}"))?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, content).map_err(|e| format!("write temp failed: {e}"))?;
    fs::set_permissions(&tmp, fs::Permissions::from_mode(mode))
        .map_err(|e| format!("chmod failed: {e}"))?;
    fs::rename(&tmp, path).map_err(|e| format!("rename failed: {e}"))
}

fn proc_start_ticks(pid: u32) -> Option<u64> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let after_comm = stat.rsplit_once(')')?.1;
    after_comm.split_whitespace().nth(19)?.parse::<u64>().ok()
}

pub(crate) fn find_main_dnsmasq() -> Option<(u32, u64, Vec<String>)> {
    let entries = fs::read_dir("/proc").ok()?;
    let mut best: Option<(u8, u32, u64, Vec<String>)> = None;
    for entry in entries.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let Ok(pid) = name.parse::<u32>() else {
            continue;
        };
        let Ok(raw) = fs::read(format!("/proc/{pid}/cmdline")) else {
            continue;
        };
        if raw.is_empty() {
            continue;
        }
        let args: Vec<String> = raw
            .split(|&b| b == 0)
            .filter(|s| !s.is_empty())
            .map(|s| String::from_utf8_lossy(s).into_owned())
            .collect();
        let is_dnsmasq = args
            .first()
            .and_then(|s| Path::new(s).file_name().and_then(|n| n.to_str()))
            == Some("dnsmasq");
        if !is_dnsmasq {
            continue;
        }
        let Some(ticks) = proc_start_ticks(pid) else {
            continue;
        };
        let conf_arg = extract_conf_file_from_args(&args);
        let is_guest = args
            .iter()
            .any(|a| a.to_ascii_lowercase().contains("guest"));
        let prio = match conf_arg.as_deref() {
            Some(DNSMASQ_MAIN_CONF) => 3,
            Some(_) if !is_guest => 2,
            None if !is_guest => 1,
            _ => 0,
        };
        if best.as_ref().is_none_or(|(bp, _, _, _)| prio > *bp) {
            best = Some((prio, pid, ticks, args));
            if prio == 3 {
                break;
            }
        }
    }
    best.map(|(_, pid, ticks, args)| (pid, ticks, args))
}

fn dnsmasq_binary() -> String {
    if Path::new("/usr/bin/dnsmasq").exists() {
        "/usr/bin/dnsmasq".into()
    } else if Path::new("/usr/sbin/dnsmasq").exists() {
        "/usr/sbin/dnsmasq".into()
    } else {
        "dnsmasq".into()
    }
}

fn test_dnsmasq_config_path(conf_path: &Path, extra_conf_dir: bool) -> Result<(), String> {
    let mut cmd = Command::new(dnsmasq_binary());
    cmd.args(["--test", "-C"]);
    cmd.arg(conf_path);
    if extra_conf_dir {
        cmd.arg(format!("--conf-dir={DNSMASQ_CONF_DIR}"));
    }
    let output = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("dnsmasq --test failed to run: {e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        Err(if err.is_empty() {
            "dnsmasq config syntax test failed".into()
        } else {
            err
        })
    }
}

pub(crate) fn test_dnsmasq_config() -> Result<(), String> {
    if let Some(conf_path) = detect_dnsmasq_conf_path() {
        let has_dir = fs::read_to_string(&conf_path)
            .map(|t| conf_has_dir(&t, DNSMASQ_CONF_DIR))
            .unwrap_or(false);
        return test_dnsmasq_config_path(&conf_path, !has_dir);
    }
    if let Some((_, _, args)) = find_main_dnsmasq() {
        let mut cmd = Command::new(dnsmasq_binary());
        cmd.arg("--test");
        for a in args.iter().skip(1) {
            cmd.arg(a);
        }
        if !argv_has_conf_dir(&args, DNSMASQ_CONF_DIR) {
            cmd.arg(format!("--conf-dir={DNSMASQ_CONF_DIR}"));
        }
        let output = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| format!("dnsmasq --test failed to run: {e}"))?;
        return if output.status.success() {
            Ok(())
        } else {
            let err = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            Err(if err.is_empty() {
                "dnsmasq config syntax test failed".into()
            } else {
                err
            })
        };
    }
    test_dnsmasq_config_path(Path::new(DNSMASQ_MAIN_CONF), false)
}

/// Move a spawned dnsmasq PID back into the OEM `rcS-zte-server.service` cgroup (if present)
/// so stopping/restarting `zwrt-datad.service` (`KillMode=control-group`) never kills dnsmasq.
fn detach_pid_from_datad_cgroup(pid: u32) {
    let pid_str = format!("{pid}\n");
    for path in [
        "/sys/fs/cgroup/systemd/system.slice/rcS-zte-server.service/cgroup.procs",
        "/sys/fs/cgroup/unified/system.slice/rcS-zte-server.service/cgroup.procs",
    ] {
        if Path::new(path).exists() {
            let _ = fs::write(path, pid_str.as_bytes());
        }
    }
}

/// Safely restart dnsmasq after a `/tmp/dnsmasq.d/*.conf` drop-in changes
/// (used by companion subsystems such as Wi-Fi Repeater DNS forwarding).
pub(crate) fn reload_dnsmasq_conf() -> Result<(), String> {
    if !dnsmasq_supported() {
        return Ok(());
    }
    let _ = ensure_dnsmasq_conf_dir()?;
    test_dnsmasq_config()?;
    let mut dummy = None;
    reload_or_restart_dnsmasq(&mut dummy, true, false).map(|_| ())
}

pub(crate) fn reload_or_restart_dnsmasq(
    loaded: &mut Option<(u32, u64)>,
    conf_changed: bool,
    hosts_changed: bool,
) -> Result<&'static str, String> {
    let existing = find_main_dnsmasq();
    if let Some((pid, ticks, _)) = &existing {
        if !conf_changed && *loaded == Some((*pid, *ticks)) {
            if !hosts_changed {
                return Ok("noop");
            }
            // Only `addn-hosts` / `dhcp-hostsfile` changed and running dnsmasq already loaded our conf-dir file.
            let rc = unsafe { libc::kill(*pid as libc::pid_t, libc::SIGHUP) };
            if rc == 0 {
                return Ok("sighup");
            }
        }
    }

    let conf_path = detect_dnsmasq_conf_path();
    let conf_has_our_dir = conf_path
        .as_ref()
        .and_then(|p| fs::read_to_string(p).ok())
        .is_some_and(|t| conf_has_dir(&t, DNSMASQ_CONF_DIR));

    let (old_identity, mut restart_args) = match existing {
        Some((pid, ticks, args)) => {
            let _ = unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline {
                if !Path::new(&format!("/proc/{pid}")).exists() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            if Path::new(&format!("/proc/{pid}")).exists() {
                let _ = unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
                std::thread::sleep(Duration::from_millis(100));
            }
            let rargs: Vec<String> = if args.len() > 1 {
                args[1..].to_vec()
            } else {
                vec![
                    "-c".into(),
                    "300".into(),
                    "-C".into(),
                    conf_path
                        .as_ref()
                        .map(|p| p.to_string_lossy().into_owned())
                        .unwrap_or_else(|| DNSMASQ_MAIN_CONF.into()),
                    "-z".into(),
                ]
            };
            (Some((pid, ticks)), rargs)
        }
        None => {
            let Some(cp) = conf_path.as_ref() else {
                *loaded = None;
                return Ok("noop");
            };
            (
                None,
                vec![
                    "-c".into(),
                    "300".into(),
                    "-C".into(),
                    cp.to_string_lossy().into_owned(),
                    "-z".into(),
                ],
            )
        }
    };

    if !conf_has_our_dir {
        let mut fake_argv = vec!["dnsmasq".to_owned()];
        fake_argv.extend(restart_args.iter().cloned());
        if !argv_has_conf_dir(&fake_argv, DNSMASQ_CONF_DIR) {
            restart_args.push(format!("--conf-dir={DNSMASQ_CONF_DIR}"));
        }
    }

    // OEM watchdog (`zte_topsw_router`) may have already respawned a fresh dnsmasq right after
    // our SIGTERM. If a new PID is already up and its config/argv loads conf-dir, adopt it!
    if let Some((new_pid, new_ticks, new_args)) = find_main_dnsmasq()
        && Some((new_pid, new_ticks)) != old_identity
        && (conf_has_our_dir || argv_has_conf_dir(&new_args, DNSMASQ_CONF_DIR))
    {
        *loaded = Some((new_pid, new_ticks));
        return Ok("restart");
    }

    let bin = dnsmasq_binary();
    let status = Command::new(&bin)
        .args(&restart_args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("dnsmasq restart failed: {e}"))?;

    if !status.success() {
        // Re-check once in case OEM watchdog raced us on port 53 in the exact same millisecond.
        std::thread::sleep(Duration::from_millis(120));
        if let Some((new_pid, new_ticks, _)) = find_main_dnsmasq()
            && Some((new_pid, new_ticks)) != old_identity
        {
            *loaded = Some((new_pid, new_ticks));
            return Ok("restart");
        }
        return Err(format!("dnsmasq exited with status {status}"));
    }

    let wait_deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < wait_deadline {
        if let Some((new_pid, new_ticks, _)) = find_main_dnsmasq() {
            detach_pid_from_datad_cgroup(new_pid);
            *loaded = Some((new_pid, new_ticks));
            return Ok("restart");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    *loaded = None;
    Ok("restart")
}

fn run_cmd(bin: &str, args: &[&str]) -> bool {
    Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn find_bin(candidates: &[&'static str]) -> Option<&'static str> {
    for &p in candidates {
        if Path::new(p).exists() {
            return Some(p);
        }
    }
    None
}

fn iptables_bin() -> Option<&'static str> {
    find_bin(&["/usr/sbin/iptables", "/sbin/iptables"])
}

fn ip6tables_bin() -> Option<&'static str> {
    find_bin(&["/usr/sbin/ip6tables", "/sbin/ip6tables"])
}

fn ipset_bin() -> Option<&'static str> {
    find_bin(&["/usr/sbin/ipset", "/sbin/ipset", "/usr/bin/ipset"])
}

fn sync_ipset(bin: &str, name: &str, family: &str, ips: &[&str]) -> bool {
    let mut script = String::new();
    script.push_str(&format!(
        "create {name} hash:net family {family} hashsize 128 maxelem 512 -exist\nflush {name}\n"
    ));
    for ip in ips {
        script.push_str(&format!("add {name} {ip} -exist\n"));
    }
    let Ok(mut child) = Command::new(bin)
        .args(["restore"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take() {
        use std::io::Write;
        let _ = stdin.write_all(script.as_bytes());
    }
    child.wait().map(|s| s.success()).unwrap_or(false)
}

fn cleanup_firewall() {
    if let Some(ipt) = iptables_bin() {
        while run_cmd(ipt, &["-D", "FORWARD", "-i", LAN_IFACE, "-j", FWD_CHAIN]) {}
        let _ = run_cmd(ipt, &["-F", FWD_CHAIN]);
        let _ = run_cmd(ipt, &["-X", FWD_CHAIN]);
        while run_cmd(
            ipt,
            &["-t", "nat", "-D", "PREROUTING", "-i", LAN_IFACE, "-j", NAT_CHAIN],
        ) {}
        let _ = run_cmd(ipt, &["-t", "nat", "-F", NAT_CHAIN]);
        let _ = run_cmd(ipt, &["-t", "nat", "-X", NAT_CHAIN]);
    }
    if let Some(ip6t) = ip6tables_bin() {
        while run_cmd(ip6t, &["-D", "FORWARD", "-i", LAN_IFACE, "-j", FWD_CHAIN]) {}
        let _ = run_cmd(ip6t, &["-F", FWD_CHAIN]);
        let _ = run_cmd(ip6t, &["-X", FWD_CHAIN]);
    }
    if let Some(ips) = ipset_bin() {
        let _ = run_cmd(ips, &["destroy", DOH_SET_V4]);
        let _ = run_cmd(ips, &["destroy", DOH_SET_V6]);
    }
}

fn firewall_jump_present(cfg: &Config) -> bool {
    let want_fwd_v4 = cfg.enabled && (cfg.block_dot || cfg.block_doh);
    let want_fwd_v6 = cfg.enabled && (cfg.block_dot || cfg.block_doh || cfg.intercept_dns);
    let want_nat = cfg.enabled && cfg.intercept_dns;
    if want_fwd_v4
        && let Some(ipt) = iptables_bin()
        && !run_cmd(ipt, &["-C", "FORWARD", "-i", LAN_IFACE, "-j", FWD_CHAIN])
    {
        return false;
    }
    if want_fwd_v6
        && let Some(ip6t) = ip6tables_bin()
        && !run_cmd(ip6t, &["-C", "FORWARD", "-i", LAN_IFACE, "-j", FWD_CHAIN])
    {
        return false;
    }
    if want_nat
        && let Some(ipt) = iptables_bin()
        && !run_cmd(
            ipt,
            &["-t", "nat", "-C", "PREROUTING", "-i", LAN_IFACE, "-j", NAT_CHAIN],
        )
    {
        return false;
    }
    true
}

/// Compute the 1-based `nat PREROUTING` insertion index for `ZWRT_ADBLOCK_NAT`
/// so it always sits immediately AFTER any leading `ZWRT_CAT_*` jump rules
/// (preventing adblock DNS interception from stealing proxied clients' DNS away
/// from the cat core on `:1053`).
fn adblock_nat_insert_position(nat_prerouting_rules: &str) -> usize {
    let mut pos = 1usize;
    for line in nat_prerouting_rules.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with("-A PREROUTING ") {
            continue;
        }
        if trimmed.contains("-j ZWRT_CAT_") {
            pos += 1;
        } else {
            break;
        }
    }
    pos
}

fn nat_prerouting_insert_pos(ipt: &str) -> String {
    let pos = Command::new(ipt)
        .args(["-t", "nat", "-S", "PREROUTING"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| adblock_nat_insert_position(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or(1);
    pos.to_string()
}

/// Apply narrow anti-bypass firewall rules (never touches normal 80/443 IPA flows).
fn apply_firewall(cfg: &Config) -> bool {
    cleanup_firewall();
    if !cfg.enabled || (!cfg.block_dot && !cfg.block_doh && !cfg.intercept_dns) {
        return false;
    }
    let mut active = false;
    let doh_v4_ok = cfg.block_doh
        && ipset_bin().is_some_and(|b| sync_ipset(b, DOH_SET_V4, "inet", BUILTIN_DOH_V4));
    let doh_v6_ok = cfg.block_doh
        && ipset_bin().is_some_and(|b| sync_ipset(b, DOH_SET_V6, "inet6", BUILTIN_DOH_V6));

    if let Some(ipt) = iptables_bin() {
        if cfg.block_dot || doh_v4_ok {
            let _ = run_cmd(ipt, &["-N", FWD_CHAIN]);
            let _ = run_cmd(ipt, &["-F", FWD_CHAIN]);
            if cfg.block_dot {
                let _ = run_cmd(
                    ipt,
                    &[
                        "-A",
                        FWD_CHAIN,
                        "-p",
                        "tcp",
                        "-m",
                        "multiport",
                        "--dports",
                        DEDICATED_ENC_DNS_PORTS,
                        "-j",
                        "REJECT",
                        "--reject-with",
                        "tcp-reset",
                    ],
                );
                let _ = run_cmd(
                    ipt,
                    &[
                        "-A",
                        FWD_CHAIN,
                        "-p",
                        "udp",
                        "-m",
                        "multiport",
                        "--dports",
                        DEDICATED_ENC_DNS_PORTS,
                        "-j",
                        "REJECT",
                        "--reject-with",
                        "icmp-port-unreachable",
                    ],
                );
            }
            if doh_v4_ok {
                let _ = run_cmd(
                    ipt,
                    &[
                        "-A",
                        FWD_CHAIN,
                        "-p",
                        "tcp",
                        "--dport",
                        "443",
                        "-m",
                        "set",
                        "--match-set",
                        DOH_SET_V4,
                        "dst",
                        "-j",
                        "REJECT",
                        "--reject-with",
                        "tcp-reset",
                    ],
                );
                let _ = run_cmd(
                    ipt,
                    &[
                        "-A",
                        FWD_CHAIN,
                        "-p",
                        "udp",
                        "--dport",
                        "443",
                        "-m",
                        "set",
                        "--match-set",
                        DOH_SET_V4,
                        "dst",
                        "-j",
                        "REJECT",
                        "--reject-with",
                        "icmp-port-unreachable",
                    ],
                );
            }
            if run_cmd(ipt, &["-I", "FORWARD", "1", "-i", LAN_IFACE, "-j", FWD_CHAIN]) {
                active = true;
            }
        }
        if cfg.intercept_dns {
            let _ = run_cmd(ipt, &["-t", "nat", "-N", NAT_CHAIN]);
            let _ = run_cmd(ipt, &["-t", "nat", "-F", NAT_CHAIN]);
            let _ = run_cmd(
                ipt,
                &[
                    "-t",
                    "nat",
                    "-A",
                    NAT_CHAIN,
                    "-p",
                    "udp",
                    "--dport",
                    "53",
                    "-j",
                    "REDIRECT",
                    "--to-ports",
                    "53",
                ],
            );
            let _ = run_cmd(
                ipt,
                &[
                    "-t",
                    "nat",
                    "-A",
                    NAT_CHAIN,
                    "-p",
                    "tcp",
                    "--dport",
                    "53",
                    "-j",
                    "REDIRECT",
                    "--to-ports",
                    "53",
                ],
            );
            let nat_pos = nat_prerouting_insert_pos(ipt);
            if run_cmd(
                ipt,
                &[
                    "-t",
                    "nat",
                    "-I",
                    "PREROUTING",
                    &nat_pos,
                    "-i",
                    LAN_IFACE,
                    "-j",
                    NAT_CHAIN,
                ],
            ) {
                active = true;
            }
        }
    }

    if let Some(ip6t) = ip6tables_bin()
        && (cfg.block_dot || doh_v6_ok || cfg.intercept_dns)
    {
        let _ = run_cmd(ip6t, &["-N", FWD_CHAIN]);
        let _ = run_cmd(ip6t, &["-F", FWD_CHAIN]);
        if cfg.intercept_dns {
            let _ = run_cmd(
                ip6t,
                &[
                    "-A",
                    FWD_CHAIN,
                    "-p",
                    "udp",
                    "--dport",
                    "53",
                    "-j",
                    "REJECT",
                    "--reject-with",
                    "icmp6-port-unreachable",
                ],
            );
            let _ = run_cmd(
                ip6t,
                &[
                    "-A",
                    FWD_CHAIN,
                    "-p",
                    "tcp",
                    "--dport",
                    "53",
                    "-j",
                    "REJECT",
                    "--reject-with",
                    "tcp-reset",
                ],
            );
        }
        if cfg.block_dot {
            let _ = run_cmd(
                ip6t,
                &[
                    "-A",
                    FWD_CHAIN,
                    "-p",
                    "tcp",
                    "-m",
                    "multiport",
                    "--dports",
                    DEDICATED_ENC_DNS_PORTS,
                    "-j",
                    "REJECT",
                    "--reject-with",
                    "tcp-reset",
                ],
            );
            let _ = run_cmd(
                ip6t,
                &[
                    "-A",
                    FWD_CHAIN,
                    "-p",
                    "udp",
                    "-m",
                    "multiport",
                    "--dports",
                    DEDICATED_ENC_DNS_PORTS,
                    "-j",
                    "REJECT",
                    "--reject-with",
                    "icmp6-port-unreachable",
                ],
            );
        }
        if doh_v6_ok {
            let _ = run_cmd(
                ip6t,
                &[
                    "-A",
                    FWD_CHAIN,
                    "-p",
                    "tcp",
                    "--dport",
                    "443",
                    "-m",
                    "set",
                    "--match-set",
                    DOH_SET_V6,
                    "dst",
                    "-j",
                    "REJECT",
                    "--reject-with",
                    "tcp-reset",
                ],
            );
            let _ = run_cmd(
                ip6t,
                &[
                    "-A",
                    FWD_CHAIN,
                    "-p",
                    "udp",
                    "--dport",
                    "443",
                    "-m",
                    "set",
                    "--match-set",
                    DOH_SET_V6,
                    "dst",
                    "-j",
                    "REJECT",
                    "--reject-with",
                    "icmp6-port-unreachable",
                ],
            );
        }
        if run_cmd(ip6t, &["-I", "FORWARD", "1", "-i", LAN_IFACE, "-j", FWD_CHAIN]) {
            active = true;
        }
    }
    active
}

/// Detect `bridge0` link-local IPv6 address (`fe80::...`) from `/proc/net/if_inet6`.
fn bridge0_link_local_v6() -> Option<String> {
    let text = fs::read_to_string("/proc/net/if_inet6").ok()?;
    for line in text.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() >= 6 && cols[5] == LAN_IFACE && cols[0].len() == 32 && cols[0].starts_with("fe80") {
            let mut segs = [0u16; 8];
            for i in 0..8 {
                segs[i] = u16::from_str_radix(&cols[0][i * 4..i * 4 + 4], 16).ok()?;
            }
            return Some(Ipv6Addr::from(segs).to_string());
        }
    }
    None
}

/// Rewrite RDNSS in `/tmp/radvd-zte.conf` and DNS in `/tmp/dhcp6s-zte.conf` to
/// point IPv6 clients at `bridge0`'s local dnsmasq instead of upstream ISP DNS.
fn apply_ipv6_dns_takeover() {
    let Some(local_v6) = bridge0_link_local_v6() else {
        return;
    };
    if let Ok(radvd) = fs::read_to_string(RADVD_CONF_PATH) {
        let rewritten = rewrite_radvd_rdnss(&radvd, &local_v6);
        if rewritten != radvd && write_atomic_mode(Path::new(RADVD_CONF_PATH), rewritten.as_bytes(), 0o644).is_ok() {
            // SIGHUP reloads radvd cleanly without dropping RA state.
            let _ = run_cmd("killall", &["-HUP", "radvd"]);
        }
    }
    if let Ok(dhcp6s) = fs::read_to_string(DHCP6S_CONF_PATH) {
        let rewritten = rewrite_dhcp6s_dns(&dhcp6s, &local_v6);
        if rewritten != dhcp6s
            && write_atomic_mode(Path::new(DHCP6S_CONF_PATH), rewritten.as_bytes(), 0o644).is_ok()
        {
            let _ = run_cmd("killall", &["-HUP", "dhcp6s"]);
        }
    }
}

pub fn rewrite_radvd_rdnss(conf: &str, local_v6: &str) -> String {
    let mut out = String::with_capacity(conf.len() + 64);
    for line in conf.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("RDNSS ") {
            let indent = &line[..line.len() - line.trim_start().len()];
            out.push_str(indent);
            out.push_str("RDNSS ");
            out.push_str(local_v6);
            if trimmed.ends_with('{') {
                out.push_str(" {\n");
            } else {
                out.push('\n');
            }
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

pub fn rewrite_dhcp6s_dns(conf: &str, local_v6: &str) -> String {
    let mut out = String::with_capacity(conf.len() + 64);
    for line in conf.lines() {
        let trimmed = line.trim();
        let matched_prefix = if trimmed.starts_with("option dns_servers ") && trimmed.ends_with(';') {
            Some("option dns_servers ")
        } else if trimmed.starts_with("option domain-name-servers ") && trimmed.ends_with(';') {
            Some("option domain-name-servers ")
        } else {
            None
        };
        if let Some(prefix) = matched_prefix {
            let indent = &line[..line.len() - line.trim_start().len()];
            out.push_str(indent);
            out.push_str(prefix);
            out.push_str(local_v6);
            out.push_str(";\n");
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub struct Store {
    config_path: PathBuf,
    subs_dir: PathBuf,
    config: Config,
    compiled: Compiled,
    loaded_dnsmasq: Option<(u32, u64)>,
    last_conf_body: String,
    firewall_active: bool,
    last_apply_error: String,
}

impl Store {
    pub fn load(data_dir: &Path) -> Self {
        let config_path = data_dir.join(STORE_FILENAME);
        let subs_dir = data_dir.join(SUBS_DIRNAME);
        let mut config = fs::read_to_string(&config_path)
            .ok()
            .and_then(|s| serde_json::from_str::<Config>(&s).ok())
            .unwrap_or_default();
        config.subscriptions.truncate(MAX_SUBSCRIPTIONS);
        let mut store = Self {
            config_path,
            subs_dir,
            config,
            compiled: Compiled::default(),
            loaded_dnsmasq: None,
            last_conf_body: String::new(),
            firewall_active: false,
            last_apply_error: String::new(),
        };
        store.recompile();
        store
    }

    pub fn is_enabled(&self) -> bool {
        self.config.enabled
    }

    #[allow(dead_code)]
    pub fn config(&self) -> &Config {
        &self.config
    }

    fn sub_cache_path(&self, id: &str) -> Option<PathBuf> {
        let safe = sanitize_sub_id(id)?;
        Some(self.subs_dir.join(format!("{safe}.txt")))
    }

    fn load_subscription_texts(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for sub in &self.config.subscriptions {
            if !sub.enabled {
                continue;
            }
            if let Some(p) = self.sub_cache_path(&sub.id)
                && let Ok(text) = fs::read_to_string(&p)
            {
                out.push((sub.name.clone(), text));
            }
        }
        out
    }

    pub fn recompile(&mut self) {
        let texts = self.load_subscription_texts();
        self.compiled = compile_all(&self.config, &texts);
    }

    fn persist(&self) -> Result<(), String> {
        let body = serde_json::to_vec_pretty(&self.config)
            .map_err(|e| format!("serialize adblock config failed: {e}"))?;
        write_atomic_mode(&self.config_path, &body, 0o600)
    }

    pub fn summary_view(&self) -> Value {
        json!({
            "supported": dnsmasq_supported(),
            "enabled": self.config.enabled,
            "total_rules": self.compiled.total_blocked(),
            "wildcard_rules": self.compiled.block_wildcards.len(),
            "hosts_rules": self.compiled.block_exact.len(),
            "allow_rules": self.compiled.allow_domains.len(),
            "custom_maps": self.compiled.custom_hosts.len(),
            "block_dot": self.config.block_dot,
            "block_doh": self.config.block_doh,
            "intercept_dns": self.config.intercept_dns,
            "firewall_active": self.firewall_active,
            "last_error": self.last_apply_error,
        })
    }

    pub fn full_view(&self) -> Value {
        json!({
            "supported": dnsmasq_supported(),
            "enabled": self.config.enabled,
            "block_dot": self.config.block_dot,
            "block_doh": self.config.block_doh,
            "intercept_dns": self.config.intercept_dns,
            "custom_rules": self.config.custom_rules,
            "subscriptions": self.config.subscriptions,
            "stats": {
                "total_rules": self.compiled.total_blocked(),
                "wildcard_rules": self.compiled.block_wildcards.len(),
                "hosts_rules": self.compiled.block_exact.len(),
                "allow_rules": self.compiled.allow_domains.len(),
                "custom_maps": self.compiled.custom_hosts.len(),
                "max_rules": MAX_TOTAL_RULES,
                "truncated": self.compiled.truncated,
            },
            "warnings": self.compiled.warnings,
            "firewall_active": self.firewall_active,
            "dnsmasq_active": self.loaded_dnsmasq.is_some() && Path::new(RUNTIME_CONF_PATH).exists(),
            "last_error": self.last_apply_error,
        })
    }

    pub fn check_domain(&self, domain: &str) -> Value {
        let mut res = self.compiled.check_domain(domain);
        if let Some(obj) = res.as_object_mut() {
            obj.insert("enabled".into(), json!(self.config.enabled));
        }
        res
    }

    pub fn is_runtime_ready(&self) -> bool {
        if !self.config.enabled {
            return true;
        }
        if !dnsmasq_supported() || !dnsmasq_conf_dir_active() {
            return false;
        }
        let needs_hosts =
            !self.compiled.block_exact.is_empty() || !self.compiled.custom_hosts.is_empty();
        self.loaded_dnsmasq.is_some()
            && Path::new(RUNTIME_CONF_PATH).exists()
            && (!needs_hosts || Path::new(RUNTIME_HOSTS_PATH).exists())
            && firewall_jump_present(&self.config)
    }

    pub fn teardown_runtime_for_reload(&mut self) {
        self.config.enabled = false;
        let _ = self.apply_runtime();
    }

    pub fn apply_runtime(&mut self) -> Result<&'static str, String> {
        if !dnsmasq_supported() {
            self.firewall_active = false;
            return Ok("noop");
        }
        let conf_path = Path::new(RUNTIME_CONF_PATH);
        let hosts_path = Path::new(RUNTIME_HOSTS_PATH);

        if !self.config.enabled {
            cleanup_firewall();
            self.firewall_active = false;
            let had_conf = conf_path.exists();
            let _ = fs::remove_file(conf_path);
            let _ = fs::remove_file(hosts_path);
            self.last_conf_body.clear();
            self.last_apply_error.clear();
            if had_conf {
                return reload_or_restart_dnsmasq(&mut self.loaded_dnsmasq, true, false);
            }
            return Ok("noop");
        }

        let injected_conf_dir = match ensure_dnsmasq_conf_dir() {
            Ok(injected) => injected,
            Err(err) => {
                self.last_apply_error = err.clone();
                return Err(err);
            }
        };

        let hosts_body = self.compiled.render_hosts_file();
        let include_hosts = !hosts_body.is_empty();
        let conf_body = self
            .compiled
            .render_dnsmasq_conf(RUNTIME_HOSTS_PATH, include_hosts);

        let prev_conf = fs::read(conf_path).ok();
        let prev_hosts = fs::read(hosts_path).ok();
        let conf_changed = injected_conf_dir || prev_conf.as_deref() != Some(conf_body.as_bytes());
        let hosts_changed = if include_hosts {
            prev_hosts.as_deref() != Some(hosts_body.as_bytes())
        } else {
            prev_hosts.is_some()
        };

        if include_hosts {
            if hosts_changed {
                write_atomic_mode(hosts_path, hosts_body.as_bytes(), 0o644)?;
            }
        } else if prev_hosts.is_some() {
            let _ = fs::remove_file(hosts_path);
        }
        if conf_changed {
            write_atomic_mode(conf_path, conf_body.as_bytes(), 0o644)?;
        }

        if conf_changed || hosts_changed {
            if let Err(err) = test_dnsmasq_config() {
                match prev_conf {
                    Some(bytes) => {
                        let _ = write_atomic_mode(conf_path, &bytes, 0o644);
                    }
                    None => {
                        let _ = fs::remove_file(conf_path);
                    }
                }
                match prev_hosts {
                    Some(bytes) => {
                        let _ = write_atomic_mode(hosts_path, &bytes, 0o644);
                    }
                    None => {
                        let _ = fs::remove_file(hosts_path);
                    }
                }
                self.last_apply_error = err.clone();
                return Err(err);
            }
        }

        // If zwrt-datad just restarted and the on-disk conf ALREADY matches what the running
        // dnsmasq loaded, adopt that dnsmasq identity so we don't needlessly restart it!
        if !conf_changed
            && self.loaded_dnsmasq.is_none()
            && let Some((pid, ticks, _)) = find_main_dnsmasq()
        {
            self.loaded_dnsmasq = Some((pid, ticks));
        }
        let mode = reload_or_restart_dnsmasq(&mut self.loaded_dnsmasq, conf_changed, hosts_changed)?;
        self.last_conf_body = conf_body;
        self.firewall_active = apply_firewall(&self.config);
        if self.config.intercept_dns {
            apply_ipv6_dns_takeover();
        }
        self.last_apply_error.clear();
        Ok(mode)
    }

    /// Lightweight periodic self-heal after cold boot, OEM sleep/wake, or 5G reconnect
    /// (OEM scripts flush iptables chains and rewrite radvd/dnsmasq configs).
    pub fn reconcile_runtime(&mut self) {
        if !self.config.enabled || !dnsmasq_supported() {
            return;
        }
        let needs_hosts =
            !self.compiled.block_exact.is_empty() || !self.compiled.custom_hosts.is_empty();
        let conf_dir_missing = !dnsmasq_conf_dir_active();
        let conf_missing = !Path::new(RUNTIME_CONF_PATH).exists();
        let hosts_missing = needs_hosts && !Path::new(RUNTIME_HOSTS_PATH).exists();
        if conf_dir_missing || conf_missing || hosts_missing {
            let _ = self.apply_runtime();
            return;
        }
        match find_main_dnsmasq() {
            Some((pid, ticks, _)) => {
                if Some((pid, ticks)) != self.loaded_dnsmasq {
                    // OEM restarted dnsmasq; since RUNTIME_CONF_PATH already exists in conf-dir,
                    // the new dnsmasq automatically loaded it. Record the new identity!
                    self.loaded_dnsmasq = Some((pid, ticks));
                }
            }
            None => {
                // dnsmasq is not running while dnsmasq.conf exists: revive it.
                let _ = reload_or_restart_dnsmasq(&mut self.loaded_dnsmasq, true, false);
            }
        }
        if !firewall_jump_present(&self.config) {
            self.firewall_active = apply_firewall(&self.config);
        }
        if self.config.intercept_dns {
            apply_ipv6_dns_takeover();
        }
    }

    pub fn set_enabled(&mut self, enabled: bool) -> Result<Value, String> {
        let prev = self.config.enabled;
        self.config.enabled = enabled;
        if let Err(err) = self.persist() {
            self.config.enabled = prev;
            return Err(err);
        }
        if let Err(err) = self.apply_runtime() {
            self.config.enabled = prev;
            let _ = self.persist();
            return Err(err);
        }
        Ok(self.summary_view())
    }

    pub fn update_config(&mut self, next: Config) -> Result<Value, String> {
        if next.custom_rules.len() > MAX_CUSTOM_RULES_BYTES {
            return Err(format!(
                "自定义规则过大（上限 {} KiB）",
                MAX_CUSTOM_RULES_BYTES / 1024
            ));
        }
        if next.subscriptions.len() > MAX_SUBSCRIPTIONS {
            return Err(format!("订阅源最多支持 {MAX_SUBSCRIPTIONS} 个"));
        }
        let mut clean_subs = Vec::with_capacity(next.subscriptions.len());
        let mut seen_ids = BTreeSet::new();
        for (idx, sub) in next.subscriptions.iter().enumerate() {
            let url = validate_sub_url(&sub.url)?;
            let id = sanitize_sub_id(&sub.id).unwrap_or_else(|| format!("sub{}", idx + 1));
            if !seen_ids.insert(id.clone()) {
                return Err(format!("重复的订阅 ID: {id}"));
            }
            let name: String = sub
                .name
                .chars()
                .filter(|c| !c.is_control())
                .collect::<String>()
                .trim()
                .chars()
                .take(64)
                .collect();
            let prev_meta = self.config.subscriptions.iter().find(|s| s.id == id);
            let url_changed = prev_meta.is_some_and(|p| p.url != url);
            clean_subs.push(Subscription {
                id,
                name: if name.is_empty() {
                    format!("订阅 {}", idx + 1)
                } else {
                    name
                },
                url,
                enabled: sub.enabled,
                rule_count: if url_changed {
                    0
                } else {
                    prev_meta.map(|p| p.rule_count).unwrap_or(0)
                },
                updated_at: if url_changed {
                    0
                } else {
                    prev_meta.map(|p| p.updated_at).unwrap_or(0)
                },
                last_error: if url_changed {
                    String::new()
                } else {
                    prev_meta.map(|p| p.last_error.clone()).unwrap_or_default()
                },
            });
        }

        // Remove cached files for deleted or URL-changed subscriptions.
        for old in &self.config.subscriptions {
            let keep = clean_subs
                .iter()
                .any(|s| s.id == old.id && s.url == old.url);
            if !keep && let Some(p) = self.sub_cache_path(&old.id) {
                let _ = fs::remove_file(p);
            }
        }

        let prev_cfg = self.config.clone();
        self.config = Config {
            enabled: next.enabled,
            block_dot: next.block_dot,
            block_doh: next.block_doh,
            intercept_dns: next.intercept_dns,
            custom_rules: next.custom_rules,
            subscriptions: clean_subs,
        };
        self.recompile();
        if let Err(err) = self.persist() {
            self.config = prev_cfg;
            self.recompile();
            return Err(err);
        }
        if let Err(err) = self.apply_runtime() {
            self.config = prev_cfg;
            self.recompile();
            let _ = self.persist();
            return Err(err);
        }
        Ok(self.full_view())
    }

    pub fn save_subscription_downloads(
        &mut self,
        downloads: Vec<(String, Result<String, String>)>,
    ) -> Result<(), String> {
        let mut headroom_err: Option<String> = None;
        for (id, result) in downloads {
            let cache_path = self.sub_cache_path(&id);
            let Some(sub) = self.config.subscriptions.iter_mut().find(|s| s.id == id) else {
                continue;
            };
            match result {
                Ok(text) => {
                    let count = count_rules_in_text(&text);
                    if let Some(path) = cache_path {
                        let existing = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                        if let Err(err) = crate::u50_sys::check_storage_headroom(
                            &self.subs_dir,
                            text.len() as u64,
                            existing,
                        ) {
                            sub.last_error = err.clone();
                            headroom_err = Some(err);
                            continue;
                        }
                        write_atomic_mode(&path, text.as_bytes(), 0o600)?;
                    }
                    sub.rule_count = count;
                    sub.updated_at = unix_now();
                    sub.last_error.clear();
                }
                Err(err) => {
                    sub.last_error = err.chars().take(160).collect();
                }
            }
        }
        self.persist()?;
        self.recompile();
        if self.config.enabled {
            let _ = self.apply_runtime();
        }
        if let Some(err) = headroom_err {
            return Err(err);
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn save_subscription_download(
        &mut self,
        id: &str,
        result: Result<String, String>,
    ) -> Result<(), String> {
        self.save_subscription_downloads(vec![(id.to_owned(), result)])
    }

    pub fn subscriptions_to_refresh(&self, target_id: Option<&str>) -> Vec<(String, String)> {
        self.config
            .subscriptions
            .iter()
            .filter(|s| match target_id {
                Some(id) => s.id == id,
                None => s.enabled,
            })
            .map(|s| (s.id.clone(), s.url.clone()))
            .collect()
    }
}

/// Download a remote subscription rule list with bounded size and timeout.
pub async fn fetch_subscription_text(url: &str) -> Result<String, String> {
    let valid = validate_sub_url(url).map_err(|e| e.to_owned())?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .connect_timeout(Duration::from_secs(8))
        .user_agent("zwrt-datad-adblock/1.0")
        .build()
        .map_err(|e| format!("HTTP 客户端初始化失败: {e}"))?;
    let mut resp = client
        .get(&valid)
        .send()
        .await
        .map_err(|e| format!("下载失败: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status().as_u16()));
    }
    if let Some(len) = resp.content_length()
        && len as usize > MAX_SUB_DOWNLOAD_BYTES
    {
        return Err(format!(
            "规则文件过大（超过 {} MiB）",
            MAX_SUB_DOWNLOAD_BYTES / (1024 * 1024)
        ));
    }
    let mut buf = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| format!("读取失败: {e}"))? {
        if buf.len() + chunk.len() > MAX_SUB_DOWNLOAD_BYTES {
            return Err(format!(
                "规则文件过大（超过 {} MiB）",
                MAX_SUB_DOWNLOAD_BYTES / (1024 * 1024)
            ));
        }
        buf.extend_from_slice(&chunk);
    }
    String::from_utf8(buf).map_err(|_| "规则文件不是有效的 UTF-8 文本".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_agh_wildcards_whitelists_hosts_and_custom_maps() {
        let cfg = Config {
            enabled: true,
            block_doh: false,
            custom_rules: "\
! AdGuard comment
# Hosts comment
||ads.example.com^
||tracker.net^$important
@@||safe.ads.example.com^
0.0.0.0 banner.site.org
127.0.0.1 pixel.site.org # inline
plain.ad.io
192.168.0.10 nas.local
##.cosmetic-rule
||weird.com^$client=192.168.0.5
"
            .into(),
            ..Default::default()
        };
        let compiled = compile_all(&cfg, &[]);
        assert!(compiled.block_wildcards.contains("ads.example.com"));
        assert!(compiled.block_wildcards.contains("tracker.net"));
        assert!(compiled.allow_domains.contains("safe.ads.example.com"));
        assert!(compiled.block_exact.contains("banner.site.org"));
        assert!(compiled.block_exact.contains("pixel.site.org"));
        assert!(compiled.block_exact.contains("plain.ad.io"));
        assert!(compiled.custom_hosts.contains_key("nas.local"));
        assert_eq!(compiled.warnings.len(), 2);

        // Domain checks
        assert_eq!(compiled.check_domain("sub.ads.example.com")["action"], "blocked");
        assert_eq!(compiled.check_domain("safe.ads.example.com")["action"], "allowed");
        assert_eq!(compiled.check_domain("a.safe.ads.example.com")["action"], "allowed");
        assert_eq!(compiled.check_domain("banner.site.org")["action"], "blocked");
        assert_eq!(compiled.check_domain("other.site.org")["action"], "passthrough");
        assert_eq!(compiled.check_domain("nas.local")["action"], "mapped");

        // Generated dnsmasq config includes whitelist override `server=/sub/#`
        let conf = compiled.render_dnsmasq_conf(RUNTIME_HOSTS_PATH, true);
        assert!(conf.contains("address=/ads.example.com/\n"));
        assert!(conf.contains("server=/safe.ads.example.com/#\n"));
        assert!(conf.contains("addn-hosts=/tmp/zwrt-adblock.hosts\n"));

        // Hosts file covers both IPv4 & IPv6 zero-blocking for exact rules
        let hosts = compiled.render_hosts_file();
        assert!(hosts.contains("0.0.0.0 banner.site.org\n"));
        assert!(hosts.contains(":: banner.site.org\n"));
        assert!(hosts.contains("192.168.0.10 nas.local\n"));
    }

    #[test]
    fn deduplicates_subdomains_and_respects_builtin_doh_override() {
        let cfg = Config {
            enabled: true,
            block_doh: true,
            custom_rules: "\
||example.com^
||sub.example.com^
0.0.0.0 deep.sub.example.com
@@||dns.alidns.com^
"
            .into(),
            ..Default::default()
        };
        let compiled = compile_all(&cfg, &[]);
        assert!(compiled.block_wildcards.contains("example.com"));
        assert!(!compiled.block_wildcards.contains("sub.example.com"));
        assert!(!compiled.block_exact.contains("deep.sub.example.com"));
        assert!(compiled.block_wildcards.contains("dns.google"));
        assert!(compiled.block_wildcards.contains("_dns.resolver.arpa"));
        assert!(!compiled.block_wildcards.contains("dns.alidns.com"));
        assert_eq!(compiled.check_domain("dns.alidns.com")["action"], "allowed");
        assert_eq!(compiled.check_domain("_dns.resolver.arpa")["action"], "blocked");
        assert_eq!(compiled.check_domain("odoh.cloudflare-dns.com")["action"], "blocked");
    }

    #[test]
    fn validates_subscription_urls_against_ssrf() {
        assert!(validate_sub_url("https://anti-ad.net/adguard.txt").is_ok());
        assert!(validate_sub_url("http://example.com/hosts.txt").is_ok());
        assert!(validate_sub_url("file:///etc/passwd").is_err());
        assert!(validate_sub_url("http://127.0.0.1:8080/goform").is_err());
        assert!(validate_sub_url("http://localhost/rules.txt").is_err());
        assert!(validate_sub_url("http://[::1]/rules.txt").is_err());
    }

    #[test]
    fn rewrites_radvd_and_dhcp6s_to_local_ipv6_dns() {
        // Inline-brace radvd style
        let radvd = "interface bridge0 {\n    RDNSS 240e:1f:1::1 240e:1f:1::2 {\n        AdvRDNSSLifetime 30;\n    };\n};\n";
        let out = rewrite_radvd_rdnss(radvd, "fe80::1");
        assert!(out.contains("    RDNSS fe80::1 {\n"));
        assert!(!out.contains("240e:1f:1::1"));
        assert_eq!(rewrite_radvd_rdnss(&out, "fe80::1"), out);

        // Actual U50 Pro OEM Allman-brace radvd style (`RDNSS <ip>\n    {`)
        let radvd_u50 = "interface bridge0\n{\n    RDNSS 2408:8000::1 2408:8000::2\n    {\n    };\n};\n";
        let out_u50 = rewrite_radvd_rdnss(radvd_u50, "fe80::b8d4:bc0c:3323:1");
        assert!(out_u50.contains("    RDNSS fe80::b8d4:bc0c:3323:1\n    {\n"));
        assert!(!out_u50.contains("2408:8000::1"));
        assert_eq!(rewrite_radvd_rdnss(&out_u50, "fe80::b8d4:bc0c:3323:1"), out_u50);

        // Standard ISC dhcp6s style
        let dhcp6s = "option domain-name-servers 240e:1f:1::1;\ninterface bridge0 {\n};\n";
        let out2 = rewrite_dhcp6s_dns(dhcp6s, "fe80::1");
        assert!(out2.contains("option domain-name-servers fe80::1;\n"));
        assert_eq!(rewrite_dhcp6s_dns(&out2, "fe80::1"), out2);

        // Actual U50 Pro OEM dhcp6s style (`option dns_servers <ip>;`)
        let dhcp6s_u50 = "interface bridge0\n{\n    option dns_servers 2408:8000::1;\n};\n";
        let out2_u50 = rewrite_dhcp6s_dns(dhcp6s_u50, "fe80::b8d4:bc0c:3323:1");
        assert!(out2_u50.contains("    option dns_servers fe80::b8d4:bc0c:3323:1;\n"));
        assert_eq!(rewrite_dhcp6s_dns(&out2_u50, "fe80::b8d4:bc0c:3323:1"), out2_u50);
    }

    #[test]
    fn store_persists_config_and_subscription_cache() {
        let tmp = std::env::temp_dir().join(format!(
            "zwrt-adblock-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let mut store = Store::load(&tmp);
        store
            .update_config(Config {
                enabled: false,
                block_dot: true,
                block_doh: true,
                intercept_dns: true,
                custom_rules: "||ads.test^\n".into(),
                subscriptions: vec![Subscription {
                    id: "antiad".into(),
                    name: "anti-AD".into(),
                    url: "https://anti-ad.net/adguard.txt".into(),
                    enabled: true,
                    rule_count: 0,
                    updated_at: 0,
                    last_error: String::new(),
                }],
            })
            .unwrap();
        store
            .save_subscription_download("antiad", Ok("||sub-ad.test^\n0.0.0.0 sub-host.test\n".into()))
            .unwrap();

        let reloaded = Store::load(&tmp);
        assert_eq!(reloaded.config().subscriptions.len(), 1);
        assert_eq!(reloaded.config().subscriptions[0].rule_count, 2);
        assert_eq!(reloaded.check_domain("sub-ad.test")["action"], "blocked");
        assert_eq!(reloaded.check_domain("sub-host.test")["action"], "blocked");
        assert_eq!(reloaded.check_domain("ads.test")["action"], "blocked");
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn matches_and_appends_dnsmasq_conf_dir_flexibly() {
        assert!(conf_has_dir("conf-dir=/tmp/dnsmasq.d\n", "/tmp/dnsmasq.d"));
        assert!(conf_has_dir("conf-dir=/tmp/dnsmasq.d/\n", "/tmp/dnsmasq.d"));
        assert!(conf_has_dir("conf-dir = /tmp/dnsmasq.d,*.conf\n", "/tmp/dnsmasq.d"));
        assert!(conf_has_dir("conf-dir=/tmp/dnsmasq.d,.bak,.tmp\n", "/tmp/dnsmasq.d"));
        assert!(!conf_has_dir("# conf-dir=/tmp/dnsmasq.d\n", "/tmp/dnsmasq.d"));
        assert!(!conf_has_dir("conf-dir=/tmp/dnsmasq.d,*.other\n", "/tmp/dnsmasq.d"));
        assert!(!conf_has_dir("conf-dir=/tmp/dnsmasq.d,.conf\n", "/tmp/dnsmasq.d"));
        assert!(!conf_has_dir("port=53\ndhcp-range=192.168.0.100,192.168.0.200\n", "/tmp/dnsmasq.d"));

        let added = append_conf_dir_line("port=53", "/tmp/dnsmasq.d");
        assert_eq!(added, "port=53\nconf-dir=/tmp/dnsmasq.d\n");
        assert_eq!(append_conf_dir_line(&added, "/tmp/dnsmasq.d"), added);

        let args1: Vec<String> = vec!["dnsmasq", "-c", "300", "-C", "/tmp/dnsmasq.conf", "-z"]
            .into_iter().map(String::from).collect();
        assert_eq!(extract_conf_file_from_args(&args1).as_deref(), Some("/tmp/dnsmasq.conf"));
        assert!(!argv_has_conf_dir(&args1, "/tmp/dnsmasq.d"));

        let args2: Vec<String> = vec!["dnsmasq", "--conf-file=/var/run/dnsmasq.conf", "--conf-dir=/tmp/dnsmasq.d,*.conf"]
            .into_iter().map(String::from).collect();
        assert_eq!(extract_conf_file_from_args(&args2).as_deref(), Some("/var/run/dnsmasq.conf"));
        assert!(argv_has_conf_dir(&args2, "/tmp/dnsmasq.d"));

        let args3: Vec<String> = vec!["dnsmasq", "-C/etc/dnsmasq.conf", "-7", "/tmp/dnsmasq.d/"]
            .into_iter().map(String::from).collect();
        assert_eq!(extract_conf_file_from_args(&args3).as_deref(), Some("/etc/dnsmasq.conf"));
        assert!(argv_has_conf_dir(&args3, "/tmp/dnsmasq.d"));
    }

    #[test]
    fn adblock_nat_inserts_after_leading_cat_chains() {
        let empty = "-P PREROUTING ACCEPT\n-A PREROUTING -j firewall_reserve_port\n";
        assert_eq!(adblock_nat_insert_position(empty), 1);

        let with_cat = "\
-P PREROUTING ACCEPT
-A PREROUTING -j ZWRT_CAT_DNS
-A PREROUTING -j ZWRT_CAT_TCP
-A PREROUTING -j firewall_reserve_port
";
        assert_eq!(adblock_nat_insert_position(with_cat), 3);
    }
}
