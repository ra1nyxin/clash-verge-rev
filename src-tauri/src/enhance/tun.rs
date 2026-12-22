use serde_yaml_ng::{Mapping, Value};

macro_rules! revise {
    ($map: expr, $key: expr, $val: expr) => {
        let ret_key = Value::String($key.into());
        $map.insert(ret_key, Value::from($val));
    };
}

pub fn use_tun(mut config: Mapping, enable: bool) -> Mapping {
    let tun_key = Value::from("tun");
    let tun_val = config.get(&tun_key);
    let mut tun_val = tun_val.map_or_else(Mapping::new, |val| {
        val.as_mapping().cloned().unwrap_or_else(Mapping::new)
    });

    if enable {
        let dns_key = Value::from("dns");
        let dns_val = config.get(&dns_key);
        let mut dns_val = dns_val.map_or_else(Mapping::new, |val| {
            val.as_mapping().cloned().unwrap_or_else(Mapping::new)
        });
        let ipv6_key = Value::from("ipv6");
        let ipv6_val = config.get(&ipv6_key).and_then(|v| v.as_bool()).unwrap_or(false);

        let current_mode = dns_val
            .get(Value::from("enhanced-mode"))
            .and_then(|v| v.as_str())
            .unwrap_or("fake-ip");

        if current_mode == "fake-ip" || !dns_val.contains_key(Value::from("enhanced-mode")) {
            revise!(dns_val, "enable", true);
            revise!(dns_val, "ipv6", ipv6_val);

            if !dns_val.contains_key(Value::from("enhanced-mode")) {
                revise!(dns_val, "enhanced-mode", "fake-ip");
            }

            if !dns_val.contains_key(Value::from("fake-ip-range")) {
                revise!(dns_val, "fake-ip-range", "198.18.0.1/16");
            }

            if ipv6_val && !dns_val.contains_key(Value::from("fake-ip-range6")) {
                revise!(dns_val, "fake-ip-range6", "2001:2::0/64");
            }
        }

        revise!(config, "dns", dns_val);
    }

    // Auto passes an empty dns-mode to Mihomo.
    // https://github.com/MetaCubeX/mihomo/blob/af0c8cd6fe314e01cad8bb6bfbe3df717262a1a0/listener/sing_tun/server.go#L277-L282
    if !tun_val.contains_key("dns-mode") {
        revise!(tun_val, "dns-mode", "");
    }

    revise!(tun_val, "enable", enable);
    revise!(config, "tun", tun_val);

    config
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tun_dns_defaults_to_auto_and_preserves_explicit_modes_without_changing_routes() -> anyhow::Result<()> {
        for enabled in [false, true] {
            let default = use_tun(Mapping::new(), enabled);
            assert_eq!(default["tun"]["dns-mode"], "");
            for mode in ["", "disabled", "native", "hijack"] {
                let config = serde_yaml_ng::from_str(&format!(
                    "tun: {{dns-mode: '{mode}', strict-route: false, auto-redirect: false}}"
                ))?;
                let generated = use_tun(config, enabled);
                assert_eq!(generated["tun"]["dns-mode"], mode);
                assert_eq!(generated["tun"]["strict-route"], false);
                assert_eq!(generated["tun"]["auto-redirect"], false);
            }
        }
        Ok(())
    }
}
