//! Wi-Fi through NetworkManager's D-Bus API. Passwords go to NetworkManager
//! inside the D-Bus call, never on a command line where `ps` would show them.

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use zbus::{
    blocking::{Connection, Proxy},
    zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value},
};

const NM: &str = "org.freedesktop.NetworkManager";
const NM_PATH: &str = "/org/freedesktop/NetworkManager";
const DEVICE: &str = "org.freedesktop.NetworkManager.Device";
const WIRELESS: &str = "org.freedesktop.NetworkManager.Device.Wireless";
const ACCESS_POINT: &str = "org.freedesktop.NetworkManager.AccessPoint";
const SETTINGS: &str = "org.freedesktop.NetworkManager.Settings";
const SETTINGS_PATH: &str = "/org/freedesktop/NetworkManager/Settings";
const CONNECTION: &str = "org.freedesktop.NetworkManager.Settings.Connection";

/// `NM_DEVICE_TYPE_WIFI`.
const TYPE_WIFI: u32 = 2;
/// Device states: activated, failed, disconnected.
const ACTIVATED: u32 = 100;
const FAILED: u32 = 120;
/// `NM_DEVICE_STATE_REASON_NO_SECRETS`: the password was refused.
const NO_SECRETS: u32 = 7;
/// AP security bits.
const PRIVACY: u32 = 0x1;
const KEY_MGMT_PSK: u32 = 0x100;
const KEY_MGMT_SAE: u32 = 0x400;

/// One network in range, the strongest access point of its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Network {
    pub ssid: String,
    /// 0–100.
    pub strength: u8,
    pub secured: bool,
    /// WPA3 only: the password goes as SAE, not PSK.
    pub sae_only: bool,
    pub active: bool,
    /// A saved connection exists: no password needed.
    pub known: bool,
    pub access_point: OwnedObjectPath,
}

/// What went wrong, in words the window can show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    WrongPassword,
    NoDevice,
    Other(String),
}

impl From<zbus::Error> for Failure {
    fn from(error: zbus::Error) -> Self {
        Failure::Other(error.to_string())
    }
}

impl From<zbus::fdo::Error> for Failure {
    fn from(error: zbus::fdo::Error) -> Self {
        Failure::Other(error.to_string())
    }
}

pub struct Wifi {
    bus: Connection,
    device: Option<OwnedObjectPath>,
}

impl std::fmt::Debug for Wifi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Wifi")
            .field("device", &self.device)
            .finish()
    }
}

impl Wifi {
    pub fn new(bus: Connection) -> Self {
        let mut wifi = Self { bus, device: None };
        wifi.device = wifi.find_device().ok().flatten();
        wifi
    }

    fn proxy<'a>(
        &self,
        path: impl TryInto<ObjectPath<'a>, Error = zbus::zvariant::Error>,
        interface: &'a str,
    ) -> zbus::Result<Proxy<'a>> {
        Proxy::new(&self.bus, NM, path.try_into()?, interface)
    }

    fn find_device(&self) -> zbus::Result<Option<OwnedObjectPath>> {
        let devices: Vec<OwnedObjectPath> = self.proxy(NM_PATH, NM)?.call("GetDevices", &())?;
        for device in devices {
            let kind: u32 = self
                .proxy(device.as_str(), DEVICE)?
                .get_property("DeviceType")?;
            if kind == TYPE_WIFI {
                return Ok(Some(device));
            }
        }
        Ok(None)
    }

    pub fn has_device(&self) -> bool {
        self.device.is_some()
    }

    fn device(&self) -> Result<&OwnedObjectPath, Failure> {
        self.device.as_ref().ok_or(Failure::NoDevice)
    }

    pub fn enabled(&self) -> bool {
        self.proxy(NM_PATH, NM)
            .and_then(|nm| nm.get_property("WirelessEnabled"))
            .unwrap_or(false)
    }

    pub fn set_enabled(&self, on: bool) -> Result<(), Failure> {
        self.proxy(NM_PATH, NM)?
            .set_property("WirelessEnabled", on)
            .map_err(Failure::from)
    }

    /// Ask for a fresh scan; the list fills in over the next seconds.
    pub fn scan(&self) -> Result<(), Failure> {
        let options: HashMap<&str, Value> = HashMap::new();
        self.proxy(self.device()?.as_str(), WIRELESS)?
            .call::<_, _, ()>("RequestScan", &(options,))
            .map_err(Failure::from)
    }

    /// Saved Wi-Fi connections: their SSID and object path.
    fn saved(&self) -> zbus::Result<Vec<(String, OwnedObjectPath)>> {
        let paths: Vec<OwnedObjectPath> = self
            .proxy(SETTINGS_PATH, SETTINGS)?
            .call("ListConnections", &())?;
        let mut saved = Vec::new();
        for path in paths {
            let settings: HashMap<String, HashMap<String, OwnedValue>> = self
                .proxy(path.as_str(), CONNECTION)?
                .call("GetSettings", &())?;
            let Some(wireless) = settings.get("802-11-wireless") else {
                continue;
            };
            if let Some(ssid) = wireless.get("ssid").and_then(bytes) {
                saved.push((String::from_utf8_lossy(&ssid).into_owned(), path));
            }
        }
        Ok(saved)
    }

    pub fn networks(&self) -> Result<Vec<Network>, Failure> {
        let device = self.device()?;
        let wireless = self.proxy(device.as_str(), WIRELESS)?;
        let points: Vec<OwnedObjectPath> = wireless.get_property("AccessPoints")?;
        let active: OwnedObjectPath = wireless.get_property("ActiveAccessPoint")?;
        let saved = self.saved().unwrap_or_default();
        let mut found = Vec::new();
        for point in points {
            let Ok(ap) = self.proxy(point.as_str(), ACCESS_POINT) else {
                continue;
            };
            // An access point can vanish between the list and the read.
            let Ok(ssid) = ap.get_property::<Vec<u8>>("Ssid") else {
                continue;
            };
            let ssid = String::from_utf8_lossy(&ssid).into_owned();
            let strength: u8 = ap.get_property("Strength").unwrap_or(0);
            let flags: u32 = ap.get_property("Flags").unwrap_or(0);
            let wpa: u32 = ap.get_property("WpaFlags").unwrap_or(0);
            let rsn: u32 = ap.get_property("RsnFlags").unwrap_or(0);
            let known = saved.iter().any(|(name, _)| *name == ssid);
            found.push(Network {
                active: point == active,
                secured: flags & PRIVACY != 0 || wpa != 0 || rsn != 0,
                sae_only: rsn & KEY_MGMT_SAE != 0 && rsn & KEY_MGMT_PSK == 0,
                ssid,
                strength,
                known,
                access_point: point.clone(),
            });
        }
        Ok(tidy(found))
    }

    /// Join `network`: a saved one as it is; else with `password` (if it
    /// needs one), saved only once it works. Waits for the outcome.
    pub fn connect(&self, network: &Network, password: Option<&str>) -> Result<(), Failure> {
        let device = self.device()?.clone();
        let nm = self.proxy(NM_PATH, NM)?;
        let root = ObjectPath::try_from("/").map_err(zbus::Error::from)?;
        let saved: Vec<OwnedObjectPath> = self
            .saved()?
            .into_iter()
            .filter(|(ssid, _)| *ssid == network.ssid)
            .map(|(_, path)| path)
            .collect();

        if password.is_none() {
            if let Some(connection) = saved.first() {
                let _: OwnedObjectPath =
                    nm.call("ActivateConnection", &(connection, &device, &root))?;
                return self.wait(&device);
            }
        }
        // A new password replaces whatever was saved for this name.
        for path in &saved {
            let _ = self
                .proxy(path.as_str(), CONNECTION)?
                .call::<_, _, ()>("Delete", &());
        }
        let settings = connection_settings(network, password);
        let (connection, _active): (OwnedObjectPath, OwnedObjectPath) = nm.call(
            "AddAndActivateConnection",
            &(settings, &device, &network.access_point),
        )?;
        let result = self.wait(&device);
        if result.is_err() {
            // A refused password is not kept as a saved network.
            let _ = self
                .proxy(connection.as_str(), CONNECTION)?
                .call::<_, _, ()>("Delete", &());
        }
        result
    }

    /// Follow the device until it is up or has given up.
    fn wait(&self, device: &OwnedObjectPath) -> Result<(), Failure> {
        let proxy = self.proxy(device.as_str(), DEVICE)?;
        let start = Instant::now();
        // Give the activation a moment to leave the old state.
        std::thread::sleep(Duration::from_millis(500));
        while start.elapsed() < Duration::from_secs(45) {
            let state: u32 = proxy.get_property("State")?;
            if state == ACTIVATED {
                return Ok(());
            }
            if state == FAILED || state == 30 && start.elapsed() > Duration::from_secs(3) {
                let (_, reason): (u32, u32) = proxy.get_property("StateReason")?;
                return Err(if reason == NO_SECRETS {
                    Failure::WrongPassword
                } else {
                    Failure::Other(format!("NetworkManager reason {reason}"))
                });
            }
            std::thread::sleep(Duration::from_millis(400));
        }
        Err(Failure::Other("timed out".into()))
    }

    pub fn disconnect(&self) -> Result<(), Failure> {
        self.proxy(self.device()?.as_str(), DEVICE)?
            .call::<_, _, ()>("Disconnect", &())
            .map_err(Failure::from)
    }

    pub fn forget(&self, ssid: &str) -> Result<(), Failure> {
        for (name, path) in self.saved()? {
            if name == ssid {
                self.proxy(path.as_str(), CONNECTION)?
                    .call::<_, _, ()>("Delete", &())?;
            }
        }
        Ok(())
    }
}

/// `ay` out of a variant.
fn bytes(value: &OwnedValue) -> Option<Vec<u8>> {
    match &**value {
        Value::Array(array) => array
            .iter()
            .map(|item| match item {
                Value::U8(byte) => Some(*byte),
                _ => None,
            })
            .collect(),
        _ => None,
    }
}

/// The new connection NetworkManager saves for `network`.
fn connection_settings<'a>(
    network: &'a Network,
    password: Option<&'a str>,
) -> HashMap<&'static str, HashMap<&'static str, Value<'a>>> {
    let mut settings = HashMap::new();
    let mut connection = HashMap::new();
    connection.insert("id", Value::from(network.ssid.as_str()));
    connection.insert("type", Value::from("802-11-wireless"));
    settings.insert("connection", connection);
    let mut wireless = HashMap::new();
    wireless.insert("ssid", Value::from(network.ssid.as_bytes().to_vec()));
    wireless.insert("mode", Value::from("infrastructure"));
    settings.insert("802-11-wireless", wireless);
    if let (true, Some(password)) = (network.secured, password) {
        let mut security = HashMap::new();
        let key = if network.sae_only { "sae" } else { "wpa-psk" };
        security.insert("key-mgmt", Value::from(key));
        security.insert("psk", Value::from(password));
        settings.insert("802-11-wireless-security", security);
    }
    settings
}

/// One entry per name (the strongest, or the active one), hidden networks
/// left out; the active first, then saved ones, then by strength.
fn tidy(found: Vec<Network>) -> Vec<Network> {
    let mut networks: Vec<Network> = Vec::new();
    for network in found.into_iter().filter(|network| !network.ssid.is_empty()) {
        match networks.iter_mut().find(|known| known.ssid == network.ssid) {
            Some(existing) => {
                let better =
                    network.active || (!existing.active && network.strength > existing.strength);
                if better {
                    *existing = network;
                }
            }
            None => networks.push(network),
        }
    }
    networks.sort_by(|a, b| {
        b.active
            .cmp(&a.active)
            .then(b.known.cmp(&a.known))
            .then(b.strength.cmp(&a.strength))
            .then(a.ssid.cmp(&b.ssid))
    });
    networks
}

#[cfg(test)]
mod tests {
    use super::*;

    fn network(ssid: &str, strength: u8, active: bool, known: bool) -> Network {
        Network {
            ssid: ssid.into(),
            strength,
            secured: true,
            sae_only: false,
            active,
            known,
            access_point: OwnedObjectPath::try_from("/ap").expect("path"),
        }
    }

    #[test]
    fn one_entry_per_name_in_a_useful_order() {
        let list = tidy(vec![
            network("Cafe", 40, false, false),
            network("Casa", 30, false, true),
            network("", 90, false, false),
            network("Cafe", 70, false, false),
            network("Vizinho", 80, false, false),
            network("Escritorio", 10, true, true),
        ]);
        let names: Vec<&str> = list.iter().map(|n| n.ssid.as_str()).collect();
        assert_eq!(names, ["Escritorio", "Casa", "Vizinho", "Cafe"]);
        assert_eq!(list[3].strength, 70);
    }

    #[test]
    fn the_password_goes_in_the_settings_with_the_right_key() {
        let mut wpa3 = network("Casa", 50, false, false);
        wpa3.sae_only = true;
        let settings = connection_settings(&wpa3, Some("s3cret"));
        let security = &settings["802-11-wireless-security"];
        assert_eq!(security["key-mgmt"], Value::from("sae"));
        assert_eq!(security["psk"], Value::from("s3cret"));
        let mut open = network("Praça", 50, false, false);
        open.secured = false;
        assert!(!connection_settings(&open, None).contains_key("802-11-wireless-security"));
    }
}
