//! Bluetooth through BlueZ's D-Bus API: the first adapter and the devices
//! it knows or sees.

use std::collections::HashMap;

use zbus::{
    blocking::{fdo::ObjectManagerProxy, Connection, Proxy},
    zvariant::{OwnedObjectPath, OwnedValue, Value},
};

const BLUEZ: &str = "org.bluez";
const ADAPTER: &str = "org.bluez.Adapter1";
const DEVICE: &str = "org.bluez.Device1";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Adapter {
    pub path: OwnedObjectPath,
    pub powered: bool,
    pub discovering: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub path: OwnedObjectPath,
    pub name: String,
    pub address: String,
    pub paired: bool,
    pub connected: bool,
    /// BlueZ's icon name: `audio-headset`, `input-mouse`…
    pub icon: String,
}

type Objects = HashMap<OwnedObjectPath, HashMap<String, HashMap<String, OwnedValue>>>;

pub struct Bluetooth {
    bus: Connection,
}

impl std::fmt::Debug for Bluetooth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Bluetooth")
    }
}

impl Bluetooth {
    pub fn new(bus: Connection) -> Self {
        Self { bus }
    }

    fn objects(&self) -> zbus::Result<Objects> {
        let manager = ObjectManagerProxy::builder(&self.bus)
            .destination(BLUEZ)?
            .path("/")?
            .build()?;
        Ok(manager
            .get_managed_objects()?
            .into_iter()
            .map(|(path, interfaces)| {
                let interfaces = interfaces
                    .into_iter()
                    .map(|(name, properties)| (name.to_string(), properties))
                    .collect();
                (path, interfaces)
            })
            .collect())
    }

    /// The adapter and its devices; `None` when there is no adapter (or
    /// BlueZ is not running).
    pub fn read(&self) -> Option<(Adapter, Vec<Device>)> {
        let objects = self.objects().ok()?;
        let (adapter, devices) = parse(&objects)?;
        Some((adapter, devices))
    }

    fn proxy<'a>(&self, path: &'a OwnedObjectPath, interface: &'a str) -> zbus::Result<Proxy<'a>> {
        Proxy::new(&self.bus, BLUEZ, path.as_str(), interface)
    }

    pub fn set_powered(&self, adapter: &OwnedObjectPath, on: bool) -> zbus::Result<()> {
        Ok(self.proxy(adapter, ADAPTER)?.set_property("Powered", on)?)
    }

    pub fn set_discovering(&self, adapter: &OwnedObjectPath, on: bool) -> zbus::Result<()> {
        let method = if on {
            "StartDiscovery"
        } else {
            "StopDiscovery"
        };
        self.proxy(adapter, ADAPTER)?.call(method, &())
    }

    /// Pair first when needed (trusted, so it reconnects by itself), then connect.
    pub fn connect(&self, device: &Device) -> zbus::Result<()> {
        let proxy = self.proxy(&device.path, DEVICE)?;
        if !device.paired {
            proxy.call::<_, _, ()>("Pair", &())?;
            proxy.set_property("Trusted", true)?;
        }
        proxy.call("Connect", &())
    }

    pub fn disconnect(&self, device: &Device) -> zbus::Result<()> {
        self.proxy(&device.path, DEVICE)?.call("Disconnect", &())
    }

    pub fn forget(&self, adapter: &OwnedObjectPath, device: &Device) -> zbus::Result<()> {
        self.proxy(adapter, ADAPTER)?
            .call("RemoveDevice", &(device.path.clone(),))
    }
}

fn flag(properties: &HashMap<String, OwnedValue>, key: &str) -> bool {
    matches!(
        properties.get(key).map(|value| &**value),
        Some(Value::Bool(true))
    )
}

fn text(properties: &HashMap<String, OwnedValue>, key: &str) -> Option<String> {
    match properties.get(key).map(|value| &**value) {
        Some(Value::Str(text)) => Some(text.to_string()),
        _ => None,
    }
}

/// The first adapter (by path) and the devices under it: connected first,
/// then paired, then by name. Unnamed devices seen in a scan are left out.
fn parse(objects: &Objects) -> Option<(Adapter, Vec<Device>)> {
    let mut adapters: Vec<(&OwnedObjectPath, &HashMap<String, OwnedValue>)> = objects
        .iter()
        .filter_map(|(path, interfaces)| Some((path, interfaces.get(ADAPTER)?)))
        .collect();
    adapters.sort_by(|a, b| a.0.as_str().cmp(b.0.as_str()));
    let (path, properties) = adapters.first()?;
    let adapter = Adapter {
        path: (*path).clone(),
        powered: flag(properties, "Powered"),
        discovering: flag(properties, "Discovering"),
    };
    let prefix = format!("{}/", adapter.path.as_str());
    let mut devices: Vec<Device> = objects
        .iter()
        .filter(|(path, _)| path.as_str().starts_with(&prefix))
        .filter_map(|(path, interfaces)| {
            let properties = interfaces.get(DEVICE)?;
            let name = text(properties, "Alias").or_else(|| text(properties, "Name"))?;
            let address = text(properties, "Address").unwrap_or_default();
            // BlueZ aliases an unnamed device to its address, dashes for colons.
            if name.replace('-', ":") == address && !flag(properties, "Paired") {
                return None;
            }
            Some(Device {
                path: path.clone(),
                name,
                address,
                paired: flag(properties, "Paired"),
                connected: flag(properties, "Connected"),
                icon: text(properties, "Icon").unwrap_or_default(),
            })
        })
        .collect();
    devices.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then(b.paired.cmp(&a.paired))
            .then(a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Some((adapter, devices))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn props(pairs: &[(&str, Value<'static>)]) -> HashMap<String, OwnedValue> {
        pairs
            .iter()
            .map(|(key, value)| {
                (
                    key.to_string(),
                    OwnedValue::try_from(value.clone()).expect("owned"),
                )
            })
            .collect()
    }

    fn path(text: &str) -> OwnedObjectPath {
        OwnedObjectPath::try_from(text).expect("path")
    }

    #[test]
    fn the_adapter_and_its_named_devices_in_order() {
        let mut objects: Objects = HashMap::new();
        objects.insert(
            path("/org/bluez/hci0"),
            HashMap::from([(
                ADAPTER.to_string(),
                props(&[
                    ("Powered", Value::from(true)),
                    ("Discovering", Value::from(false)),
                ]),
            )]),
        );
        let device = |alias: &str, address: &str, paired: bool, connected: bool| {
            HashMap::from([(
                DEVICE.to_string(),
                props(&[
                    ("Alias", Value::from(alias.to_string())),
                    ("Address", Value::from(address.to_string())),
                    ("Paired", Value::from(paired)),
                    ("Connected", Value::from(connected)),
                ]),
            )])
        };
        objects.insert(
            path("/org/bluez/hci0/dev_1"),
            device("Teclado", "AA:01", true, false),
        );
        objects.insert(
            path("/org/bluez/hci0/dev_2"),
            device("Fone", "AA:02", true, true),
        );
        objects.insert(
            path("/org/bluez/hci0/dev_3"),
            device("AA-03", "AA:03", false, false),
        );
        objects.insert(
            path("/org/bluez/hci0/dev_4"),
            device("caixa", "AA:04", false, false),
        );

        let (adapter, devices) = parse(&objects).expect("adapter");
        assert!(adapter.powered && !adapter.discovering);
        let names: Vec<&str> = devices.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["Fone", "Teclado", "caixa"]);
    }

    #[test]
    fn no_adapter_no_bluetooth() {
        assert!(parse(&HashMap::new()).is_none());
    }
}
