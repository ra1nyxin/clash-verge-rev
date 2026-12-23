//! WinINet operations restricted to the default LAN connection.
use super::WindowsProxy;
use anyhow::Result;
use clash_verge_logging::{Type, logging};
use std::time::Duration;
use sysproxy::{Autoproxy, Sysproxy};
use sysproxy::{GuardType, guard::GuardState};
use tokio::sync::watch;
use windows::Win32::{
    Foundation::{GlobalFree, HGLOBAL},
    Networking::WinInet::{
        INTERNET_OPTION_PER_CONNECTION_OPTION, INTERNET_OPTION_PROXY_SETTINGS_CHANGED, INTERNET_OPTION_REFRESH,
        INTERNET_PER_CONN, INTERNET_PER_CONN_AUTOCONFIG_URL, INTERNET_PER_CONN_FLAGS, INTERNET_PER_CONN_FLAGS_UI,
        INTERNET_PER_CONN_OPTION_LISTW, INTERNET_PER_CONN_OPTIONW, INTERNET_PER_CONN_OPTIONW_0,
        INTERNET_PER_CONN_PROXY_BYPASS, INTERNET_PER_CONN_PROXY_SERVER, InternetQueryOptionW, InternetSetOptionW,
        PROXY_TYPE_AUTO_DETECT, PROXY_TYPE_AUTO_PROXY_URL, PROXY_TYPE_DIRECT, PROXY_TYPE_PROXY,
    },
};
use windows::core::PWSTR;

impl WindowsProxy {
    pub(super) fn target(sys: &Sysproxy, auto: &Autoproxy) -> Self {
        Self {
            manual: sys
                .enable
                .then(|| (format!("{}:{}", sys.host, sys.port), sys.bypass.clone())),
            pac: auto.enable.then(|| auto.url.clone()),
        }
    }

    fn active(flags: u32, server: String, bypass: String, url: String) -> Self {
        Self {
            manual: (flags & PROXY_TYPE_PROXY != 0).then_some((server, bypass)),
            pac: (flags & PROXY_TYPE_AUTO_PROXY_URL != 0).then_some(url),
        }
    }

    pub(super) fn read() -> Result<(Self, u32)> {
        // FLAGS_UI preserves the user's auto-detect preference even when WPAD failed.
        let mut options = [
            INTERNET_PER_CONN_FLAGS,
            INTERNET_PER_CONN(INTERNET_PER_CONN_FLAGS_UI),
            INTERNET_PER_CONN_PROXY_SERVER,
            INTERNET_PER_CONN_PROXY_BYPASS,
            INTERNET_PER_CONN_AUTOCONFIG_URL,
        ]
        .map(|dw_option| INTERNET_PER_CONN_OPTIONW {
            dwOption: dw_option,
            ..Default::default()
        });
        let mut list = lan_list(&mut options);
        let mut size = list.dwSize;
        // SAFETY: list and its option array remain live through the synchronous call.
        unsafe {
            InternetQueryOptionW(
                None,
                INTERNET_OPTION_PER_CONNECTION_OPTION,
                Some((&raw mut list).cast()),
                &mut size,
            )
            .map_err(sysproxy::Error::SystemCall)?;
        }
        // Select each union member by its WinINet option, independent of array order.
        let (mut flags, mut preference) = (0, 0);
        let (mut server, mut bypass, mut url) = (Ok(String::new()), Ok(String::new()), Ok(String::new()));
        for option in options {
            // SAFETY: both flags options return DWORDs. Only the three string
            // options below return caller-owned GlobalAlloc buffers.
            let field = match option.dwOption {
                INTERNET_PER_CONN_FLAGS => {
                    flags = unsafe { option.Value.dwValue };
                    continue;
                }
                INTERNET_PER_CONN(INTERNET_PER_CONN_FLAGS_UI) => {
                    preference = unsafe { option.Value.dwValue };
                    continue;
                }
                INTERNET_PER_CONN_PROXY_SERVER => &mut server,
                INTERNET_PER_CONN_PROXY_BYPASS => &mut bypass,
                INTERNET_PER_CONN_AUTOCONFIG_URL => &mut url,
                _ => continue,
            };
            let value = unsafe { option.Value.pszValue };
            if !value.is_null() {
                // Defer decoding errors until all strings have been freed.
                unsafe {
                    *field = value.to_string();
                    let _ = GlobalFree(Some(HGLOBAL(value.0.cast())));
                }
            }
        }
        Ok((Self::active(flags, server?, bypass?, url?), preference))
    }

    pub(super) fn set(&self, preference: u32) -> Result<(), (bool, anyhow::Error)> {
        self.set_with(
            preference,
            |list| {
                // SAFETY: write keeps both options and their UTF-16 buffers alive.
                unsafe {
                    InternetSetOptionW(
                        None,
                        INTERNET_OPTION_PER_CONNECTION_OPTION,
                        Some(std::ptr::from_ref(list).cast()),
                        list.dwSize,
                    )
                }
            },
            || {
                // SAFETY: neither notification takes a buffer.
                unsafe {
                    InternetSetOptionW(None, INTERNET_OPTION_PROXY_SETTINGS_CHANGED, None, 0)?;
                    InternetSetOptionW(None, INTERNET_OPTION_REFRESH, None, 0)
                }
            },
        )
    }

    fn set_with(
        &self,
        preference: u32,
        set: impl FnOnce(&INTERNET_PER_CONN_OPTION_LISTW) -> windows::core::Result<()>,
        notify: impl FnOnce() -> windows::core::Result<()>,
    ) -> Result<(), (bool, anyhow::Error)> {
        self.write(preference, set).map_err(|error| (false, error))?;
        // Only a completed setter gives us a target to compensate.
        notify().map_err(|error| (true, sysproxy::Error::SystemCall(error).into()))
    }

    pub(super) fn apply(&self) -> Result<(), (bool, anyhow::Error)> {
        let (current, preference) = Self::read().map_err(|error| (false, error))?;
        if current == *self {
            return Ok(());
        }
        self.set(preference)
    }
}

fn lan_list(options: &mut [INTERNET_PER_CONN_OPTIONW]) -> INTERNET_PER_CONN_OPTION_LISTW {
    INTERNET_PER_CONN_OPTION_LISTW {
        dwSize: size_of::<INTERNET_PER_CONN_OPTION_LISTW>() as u32,
        // A null connection selects LAN. Never enumerate or modify RAS entries.
        pszConnection: PWSTR::null(),
        dwOptionCount: options.len() as u32,
        pOptions: options.as_mut_ptr(),
        ..Default::default()
    }
}

impl WindowsProxy {
    fn write(
        &self,
        previous: u32,
        set: impl FnOnce(&INTERNET_PER_CONN_OPTION_LISTW) -> windows::core::Result<()>,
    ) -> Result<()> {
        let mut flags = PROXY_TYPE_DIRECT | (previous & PROXY_TYPE_AUTO_DETECT);
        let mut options = vec![INTERNET_PER_CONN_OPTIONW::default()];
        let mut strings = Vec::new();
        let mut add = |dw_option, value: &str| -> Result<()> {
            anyhow::ensure!(!value.contains('\0'), "invalid proxy setting");
            let mut wide: Vec<_> = value.encode_utf16().chain([0]).collect();
            options.push(INTERNET_PER_CONN_OPTIONW {
                dwOption: dw_option,
                Value: INTERNET_PER_CONN_OPTIONW_0 {
                    pszValue: PWSTR(wide.as_mut_ptr()),
                },
            });
            strings.push(wide);
            Ok(())
        };
        if let Some((server, bypass)) = &self.manual {
            flags |= PROXY_TYPE_PROXY;
            add(INTERNET_PER_CONN_PROXY_SERVER, server)?;
            add(INTERNET_PER_CONN_PROXY_BYPASS, bypass)?;
        }
        if let Some(url) = &self.pac {
            flags |= PROXY_TYPE_AUTO_PROXY_URL;
            add(INTERNET_PER_CONN_AUTOCONFIG_URL, url)?;
        }
        options[0].dwOption = INTERNET_PER_CONN_FLAGS;
        options[0].Value.dwValue = flags;
        set(&lan_list(&mut options)).map_err(|error| sysproxy::Error::SystemCall(error).into())
    }
}

// sysproxy's built-in guard calls its all-connections setters on drift.
pub(super) struct GuardMonitor {
    target: GuardType,
    interval: Duration,
    run: watch::Sender<Option<Duration>>,
}

pub(super) struct Idle(watch::Sender<Option<Duration>>);

impl Idle {
    pub(super) async fn wait_timeout(self, timeout: Duration) -> bool {
        tokio::time::timeout(timeout, self.0.closed()).await.is_ok()
    }
}

impl GuardMonitor {
    pub(super) fn new(target: GuardType, interval: Duration) -> Self {
        Self {
            target,
            interval,
            run: watch::channel(None).0,
        }
    }

    pub(super) fn set_guard_type(&mut self, target: GuardType) {
        self.target = target;
    }

    pub(super) fn set_interval(&mut self, interval: Duration) {
        self.interval = interval;
        self.run.send_if_modified(|current| {
            if current.is_some() && *current != Some(interval) {
                *current = Some(interval);
                return true;
            }
            false
        });
    }

    pub(super) fn get_state(&self) -> GuardState {
        if self.run.is_closed() {
            GuardState::Stopped
        } else {
            GuardState::Running
        }
    }

    pub(super) fn shutdown(&self) -> Idle {
        self.run.send_replace(None);
        Idle(self.run.clone())
    }

    pub(super) fn start(&mut self) -> bool {
        self.start_with(|target| {
            if let Err((_, error)) = target.apply() {
                logging!(warn, Type::Core, "LAN proxy guard failed: {error:#}");
            }
        })
    }

    fn start_with(&mut self, mut check: impl FnMut(&WindowsProxy) + Send + 'static) -> bool {
        if !self.run.is_closed() {
            return false;
        }
        let mut target = match &self.target {
            GuardType::None => return false,
            GuardType::Sysproxy(sys) => WindowsProxy::target(sys, &Autoproxy::default()),
            GuardType::Autoproxy(auto) => WindowsProxy::target(&Sysproxy::default(), auto),
        };
        let (run, mut state) = watch::channel(Some(self.interval));
        self.run = run;
        tokio::spawn(async move {
            loop {
                let Some(interval) = *state.borrow_and_update() else {
                    break;
                };
                // Move the receiver into each blocking task. A timed-out drain
                // must not signal idle while WinINet is still writing.
                let Ok(next) = tokio::task::spawn_blocking(move || {
                    check(&target);
                    (state, target, check)
                })
                .await
                else {
                    break;
                };
                (state, target, check) = next;
                tokio::select! {
                    changed = state.changed() => if changed.is_err() { break },
                    _ = tokio::time::sleep(interval.max(Duration::from_secs(1))) => {}
                }
            }
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Duration, GuardMonitor, PROXY_TYPE_AUTO_DETECT, PROXY_TYPE_AUTO_PROXY_URL, PROXY_TYPE_DIRECT, PROXY_TYPE_PROXY,
        Sysproxy, WindowsProxy,
    };

    #[test]
    fn lan_set_failure_preserves_system_call_for_exit_retry() {
        let failed = WindowsProxy::default().set_with(
            0,
            |_| Err(windows::core::Error::from_hresult(windows::Win32::Foundation::E_FAIL)),
            || unreachable!(),
        );
        assert!(failed.is_err_and(|(written, error)| !written
            && matches!(
                error.downcast_ref::<sysproxy::Error>(),
                Some(sysproxy::Error::SystemCall(_))
            )));
    }

    #[test]
    fn invalid_pac_is_rejected_before_writing() {
        let target = WindowsProxy {
            manual: None,
            pac: Some("http://bad\0/pac".into()),
        };
        let result = target.set_with(0, |_| unreachable!(), || unreachable!());
        assert!(matches!(result, Err((false, _))));
    }

    #[tokio::test]
    async fn exit_can_release_a_written_pac_after_notification_and_compensation_fail() -> anyhow::Result<()> {
        let owner = super::super::Sysopt::default();
        let pac = sysproxy::Autoproxy {
            enable: true,
            url: "http://localhost/pac".into(),
        };
        let sys = Sysproxy::default();
        let target = WindowsProxy::target(&sys, &pac);
        let (written, error) = target
            .set_with(
                0,
                |_| Ok(()),
                || Err(windows::core::Error::from_hresult(windows::Win32::Foundation::E_FAIL)),
            )
            .err()
            .ok_or_else(|| anyhow::anyhow!("notification unexpectedly succeeded"))?;
        let _ = owner
            .recover_from_failed_write(error, written, false, (sys, pac), async |_, _| {
                anyhow::bail!("failed to read LAN")
            })
            .await;
        let (sys, auto) = owner.inner_proxy.read().clone();
        let mut cleared = false;
        super::super::release_windows_proxy(
            &sys,
            &auto,
            || Ok((target, 0)),
            |_| {
                cleared = true;
                Ok(())
            },
        )?;
        assert!(cleared);
        Ok(())
    }

    #[test]
    fn manual_pac_and_release_only_write_lan_and_keep_auto_detection() -> anyhow::Result<()> {
        let base = PROXY_TYPE_DIRECT | PROXY_TYPE_AUTO_DETECT;
        for (manual, pac, flags) in [
            (
                Some(("127.0.0.1:7897".into(), "localhost".into())),
                None,
                base | PROXY_TYPE_PROXY,
            ),
            (
                None,
                Some("http://localhost/pac".into()),
                base | PROXY_TYPE_AUTO_PROXY_URL,
            ),
            (None, None, base),
        ] {
            let mut called = false;
            WindowsProxy { manual, pac }.write(PROXY_TYPE_AUTO_DETECT, |list| {
                assert!(list.pszConnection.is_null());
                assert_eq!(unsafe { (*list.pOptions).Value.dwValue }, flags);
                called = true;
                Ok(())
            })?;
            assert!(called);
        }
        Ok(())
    }

    #[test]
    fn inactive_strings_do_not_establish_ownership() {
        let snapshot = WindowsProxy::active(
            PROXY_TYPE_DIRECT,
            "external:8888".into(),
            "localhost".into(),
            "http://old/pac".into(),
        );
        assert!(snapshot.pac.is_none() && snapshot.manual.is_none());
        let snapshot = WindowsProxy::active(
            PROXY_TYPE_DIRECT | PROXY_TYPE_PROXY | PROXY_TYPE_AUTO_PROXY_URL,
            "external:8888".into(),
            "localhost".into(),
            "http://other/pac".into(),
        );
        assert_eq!(snapshot.pac.as_deref(), Some("http://other/pac"));
        assert_eq!(snapshot.manual, Some(("external:8888".into(), "localhost".into())));
    }

    #[tokio::test]
    async fn guard_shutdown_drains_a_pending_lan_write() {
        let (started, mut tick) = tokio::sync::mpsc::unbounded_channel();
        let (release, pending) = std::sync::mpsc::channel();
        let mut guard = GuardMonitor::new(
            sysproxy::GuardType::Sysproxy(Sysproxy {
                enable: true,
                ..Default::default()
            }),
            Duration::from_secs(30),
        );
        assert!(guard.start_with(move |_| {
            let _ = started.send(());
            let _ = pending.recv_timeout(Duration::from_secs(5));
        }));
        assert_eq!(tick.recv().await, Some(()));
        assert!(!guard.shutdown().wait_timeout(Duration::from_millis(10)).await);
        assert!(release.send(()).is_ok());
        assert!(guard.shutdown().wait_timeout(Duration::from_secs(2)).await);
        assert!(guard.get_state().is_stopped());
    }
}
