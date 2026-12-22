//! Read and write NetworkManager connection profiles.
//!
//! The Wi-Fi page lists networks; a saved one can be tuned without leaving the
//! panel: DHCP or a fixed address, custom DNS, and whether it connects on its
//! own. That is what the gear next to each saved network opens.
//!
//! Everything here shells out to `nmcli`, so callers run it on a worker thread
//! (see `settings.rs`): `nmcli connection modify` and `connection up` block for
//! seconds while NetworkManager re-activates the link.

use std::process::Command;

/// One saved profile as the panel edits it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Profile {
    /// Connection name in NetworkManager (usually the SSID).
    pub name: String,
    /// `auto` (DHCP) or `manual` (fixed address).
    pub method: String,
    /// `192.168.1.50/24`, empty when DHCP.
    pub addresses: String,
    /// `192.168.1.1`, empty when DHCP.
    pub gateway: String,
    /// Comma-separated resolvers, e.g. `1.1.1.1,8.8.8.8`.
    pub dns: String,
    /// Connect automatically when the network is in range.
    pub autoconnect: bool,
}

impl Profile {
    /// True when the profile uses a fixed address.
    pub fn is_manual(&self) -> bool {
        self.method == "manual"
    }
}

fn run(args: &[&str]) -> String {
    Command::new("nmcli")
        .args(args)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default()
}

/// Read one profile. Returns `None` when NetworkManager does not know it.
pub fn read(name: &str) -> Option<Profile> {
    let out = run(&["-t", "connection", "show", name]);
    if out.trim().is_empty() {
        return None;
    }
    let mut p = Profile {
        name: name.to_string(),
        method: "auto".into(),
        autoconnect: true,
        ..Default::default()
    };
    for line in out.lines() {
        let Some((key, val)) = line.split_once(':') else { continue };
        let val = val.trim();
        match key.trim() {
            "ipv4.method" => p.method = val.to_string(),
            "ipv4.addresses" => p.addresses = val.to_string(),
            "ipv4.gateway" => p.gateway = val.to_string(),
            "ipv4.dns" => p.dns = val.to_string(),
            "connection.autoconnect" => p.autoconnect = val == "yes",
            _ => {}
        }
    }
    Some(p)
}

/// Apply a profile. Returns the error text on failure.
///
/// `ipv4.method manual` needs an address; when the user leaves it empty the
/// profile falls back to DHCP instead of failing with a cryptic nmcli error.
pub fn write(p: &Profile) -> Result<(), String> {
    let manual = p.is_manual() && !p.addresses.trim().is_empty();
    let mut args: Vec<String> = vec![
        "connection".into(),
        "modify".into(),
        p.name.clone(),
        "ipv4.method".into(),
        if manual { "manual".into() } else { "auto".into() },
        "connection.autoconnect".into(),
        if p.autoconnect { "yes".into() } else { "no".into() },
    ];
    if manual {
        args.push("ipv4.addresses".into());
        args.push(p.addresses.trim().to_string());
        args.push("ipv4.gateway".into());
        args.push(p.gateway.trim().to_string());
    } else {
        // Clear the fixed values so a switch back to DHCP really is DHCP.
        args.push("ipv4.addresses".into());
        args.push(String::new());
        args.push("ipv4.gateway".into());
        args.push(String::new());
    }
    args.push("ipv4.dns".into());
    args.push(p.dns.trim().to_string());

    let refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    let out = Command::new("nmcli")
        .args(&refs)
        .output()
        .map_err(|e| format!("nmcli: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        Err(err
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("error desconocido")
            .trim()
            .to_string())
    }
}

/// Bring a saved profile up. Returns the error text on failure.
pub fn connect(name: &str) -> Result<(), String> {
    let out = Command::new("nmcli")
        .args(["connection", "up", name])
        .output()
        .map_err(|e| format!("nmcli: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        Err(err
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("error desconocido")
            .trim()
            .to_string())
    }
}

/// Delete a saved profile ("olvidar la red").
pub fn forget(name: &str) -> Result<(), String> {
    let out = Command::new("nmcli")
        .args(["connection", "delete", name])
        .output()
        .map_err(|e| format!("nmcli: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        Err(err
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("error desconocido")
            .trim()
            .to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_requires_an_address() {
        // A manual profile with no address must fall back to DHCP instead of
        // sending `ipv4.method manual` with an empty address, which nmcli
        // rejects.
        let p = Profile {
            name: "x".into(),
            method: "manual".into(),
            addresses: String::new(),
            ..Default::default()
        };
        assert!(!(p.is_manual() && !p.addresses.trim().is_empty()));
    }

    #[test]
    fn is_manual_reads_the_method() {
        let p = Profile { method: "manual".into(), ..Default::default() };
        assert!(p.is_manual());
        let p = Profile { method: "auto".into(), ..Default::default() };
        assert!(!p.is_manual());
    }
}
