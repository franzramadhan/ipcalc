//! Who announces a public address, and roughly where it is: ASN, provider,
//! reverse DNS and geolocation from ipinfo.io. The only outbound call this
//! component makes; the fetch itself lives in `main.rs` (wasm-only), so the
//! parsing and the facts here are testable natively.

use crate::calc::{bits, fact, mask, parse, render_prompt, width};
use serde_json::{Value, json};
use std::net::IpAddr;

/// The address to look up: the network address of `input`, only when it is
/// public. Errors never echo the input.
pub fn target(input: &str) -> Result<IpAddr, String> {
    let p = parse(input)?;
    let w = width(p.ip);
    let ip = crate::calc::addr(bits(p.ip) & mask(p.prefix, w), w);
    let kind = crate::calc::calc(&ip.to_string(), None)?["kind"].as_str().unwrap_or("").to_string();
    if kind != "public" && kind != "global" {
        return Err(format!(
            "Only public addresses have an owner on the internet. This one is {kind}: no ASN announces it in BGP, so there is no provider or location to look up."
        ));
    }
    Ok(ip)
}

pub fn url(ip: IpAddr) -> String {
    format!("https://ipinfo.io/{ip}/json")
}

/// Facts from ipinfo.io's JSON answer (`status` is its HTTP status). The
/// error is safe to show the user.
pub fn answer(ip: IpAddr, status: u16, body: &str) -> Result<Value, String> {
    if status == 429 {
        return Err("The lookup service (ipinfo.io) is rate limiting this server. Try again later.".into());
    }
    let v: Value = serde_json::from_str(body).map_err(|_| "The lookup service (ipinfo.io) sent an answer ipcalc cannot read.".to_string())?;
    if status != 200 || v.get("error").is_some() {
        return Err(format!("The lookup service (ipinfo.io) answered HTTP {status}."));
    }
    if v["bogon"] == true {
        return Err("ipinfo.io reports this address as a bogon (not routed on the internet).".into());
    }
    let s = |k: &str| v[k].as_str().filter(|s| !s.is_empty());
    // "AS15169 Google LLC"
    let (asn, org) = match s("org") {
        Some(o) if o.starts_with("AS") => o.split_once(' ').unwrap_or((o, "")),
        Some(o) => ("unknown", o),
        None => ("unknown", ""),
    };
    let mut f = vec![
        fact("Address", ip.to_string(), "The address looked up. For a prefix, ipcalc looks up its network address; the rest of a large block can belong to someone else."),
        fact("ASN", asn, "Autonomous System Number: the network that announces this address in BGP, with one routing policy. Same idea in IPv4 and IPv6; many networks announce both families from one ASN."),
    ];
    if !org.is_empty() {
        f.push(fact("Provider", org, "The organization behind the ASN: an ISP, cloud, hosting company or enterprise. Traffic to this address enters its network. It is not always the end user: a cloud customer's address shows the cloud."));
    }
    if let Some(h) = s("hostname") {
        f.push(fact("Reverse DNS", h, "The PTR record, set by whoever controls the address block (in-addr.arpa for IPv4, ip6.arpa for IPv6). Often names the provider, the city or the role."));
    }
    if v["anycast"] == true {
        f.push(fact("Anycast", "yes", "The same prefix is announced from many places and BGP sends you to the nearest one. The location below is only one of them."));
    }
    let place: Vec<&str> = ["city", "region", "country"].iter().filter_map(|k| s(k)).collect();
    if !place.is_empty() {
        f.push(fact("Location", place.join(", "), "Estimated from registry data and measurements, not from the address itself. Usually right for the country, often wrong for the city; VPN, mobile, satellite and cloud addresses can be far off."));
    }
    if let Some(l) = s("loc") {
        f.push(fact("Coordinates", l, "Latitude, longitude of the estimate above: a point near the city, never the exact device."));
    }
    if let Some(t) = s("timezone") {
        f.push(fact("Time zone", t, "The time zone of the estimated location."));
    }
    f.push(fact("Source", "ipinfo.io", "Looked up live by this server and cached for a day. The address is sent to ipinfo.io; nothing is stored here."));

    let qs = [
        "What is an ASN, and how does BGP use it to route my traffic to this address?",
        "How accurate is IP geolocation, and why can it be wrong (VPN, mobile, anycast, cloud)?",
        "How do I find who is responsible for this address, for example to report abuse (RDAP, WHOIS, the regional internet registries)?",
    ];
    let title = if org.is_empty() { format!("{ip}: {asn}") } else { format!("{ip}: {asn} {org}") };
    Ok(json!({"title": title, "facts": f, "prompt": render_prompt(&f, "", &qs)}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets() {
        assert_eq!(target("8.8.8.8").unwrap().to_string(), "8.8.8.8");
        assert_eq!(target("8.8.8.0/24").unwrap().to_string(), "8.8.8.0");
        assert_eq!(target("8.8.8.8/32").unwrap().to_string(), "8.8.8.8");
        assert_eq!(target("2606:4700::1111/128").unwrap().to_string(), "2606:4700::1111");
        assert_eq!(target("2606:4700::1111/32").unwrap().to_string(), "2606:4700::");
        for bad in ["10.0.0.1", "192.168.1.0/24", "100.64.0.1", "127.0.0.1", "0.0.0.0/0", "fe80::1", "fd00::1", "2001:db8::1", "::1", "::/0", "::ffff:8.8.8.8", "ff02::1", "nope", ""] {
            assert!(target(bad).is_err(), "{bad}");
        }
        assert!(!target("10.0.0.1").unwrap_err().contains("10.0.0.1"));
    }

    #[test]
    fn answers() {
        let ip: IpAddr = "8.8.8.8".parse().unwrap();
        let body = r#"{"ip":"8.8.8.8","hostname":"dns.google","city":"Mountain View","region":"California","country":"US","loc":"37.4056,-122.0775","org":"AS15169 Google LLC","timezone":"America/Los_Angeles","anycast":true}"#;
        let v = answer(ip, 200, body).unwrap();
        assert_eq!(v["title"], "8.8.8.8: AS15169 Google LLC");
        assert_eq!(get_of(&v, "ASN").as_deref(), Some("AS15169"));
        assert_eq!(get_of(&v, "Provider").as_deref(), Some("Google LLC"));
        assert_eq!(get_of(&v, "Reverse DNS").as_deref(), Some("dns.google"));
        assert_eq!(get_of(&v, "Anycast").as_deref(), Some("yes"));
        assert_eq!(get_of(&v, "Location").as_deref(), Some("Mountain View, California, US"));
        assert!(v["facts"].as_array().unwrap().iter().all(|f| !f["why"].as_str().unwrap().is_empty()));
        assert!(v["prompt"].as_str().unwrap().contains("ASN: AS15169"));

        let ip6: IpAddr = "2a00:1450:4001::1".parse().unwrap();
        let v = answer(ip6, 200, r#"{"ip":"2a00:1450:4001::1","country":"DE","org":"AS15169 Google LLC"}"#).unwrap();
        assert_eq!(get_of(&v, "Location").as_deref(), Some("DE"));
        assert_eq!(get_of(&v, "Anycast"), None);
        assert_eq!(get_of(&v, "Reverse DNS"), None);

        let v = answer(ip, 200, r#"{"ip":"8.8.8.8"}"#).unwrap();
        assert_eq!(v["title"], "8.8.8.8: unknown");
        assert!(answer(ip, 200, r#"{"ip":"8.8.8.8","bogon":true}"#).is_err());
        assert!(answer(ip, 429, "Too many requests").unwrap_err().contains("rate limiting"));
        assert!(answer(ip, 403, r#"{"error":{"title":"x"}}"#).unwrap_err().contains("403"));
        assert!(answer(ip, 200, "<html>").is_err());
    }

    fn get_of(v: &Value, l: &str) -> Option<String> {
        v["facts"].as_array().unwrap().iter().find(|f| f["label"] == l).map(|f| f["value"].as_str().unwrap().to_string())
    }
}
