//! Signed client update policy and progress. The shared mutex covers short
//! state transitions only, never HTTP, filesystem calls or thread joins.
use super::*;
use chrono::{DateTime, Utc};
use pmman_protocol::{release::Manifest, ClientUpdate};

mod files;

#[derive(Default)]
struct Updates {
    report: ClientUpdate,
    // An optional-channel check must not clear an already known stable floor.
    stable_deadline: Option<DateTime<Utc>>,
    beta_deadline: Option<DateTime<Utc>>,
}

impl Updates {
    fn observed(&self, now: DateTime<Utc>) -> ClientUpdate {
        let mut report = self.report.clone();
        report.mandatory = [self.stable_deadline, self.beta_deadline]
            .into_iter()
            .flatten()
            .any(|deadline| deadline <= now);
        report
    }

    fn begin(&mut self, download: bool) -> Result<(), String> {
        if matches!(self.report.state.as_str(), "checking" | "downloading") {
            return Err("正在处理更新请求，请稍后重试".into());
        }
        self.report = ClientUpdate {
            current_version: CLIENT_DISPLAY_VERSION.into(),
            state: if download { "downloading" } else { "checking" }.into(),
            message: if download {
                "正在下载更新"
            } else {
                "正在检查更新"
            }
            .into(),
            ..Default::default()
        };
        Ok(())
    }

    fn set_release(
        &mut self,
        channel: &str,
        manifest: Option<&Manifest>,
        download: bool,
    ) -> Result<(), String> {
        let deadline = manifest
            .and_then(|m| m.mandatory_after.as_deref())
            .map(DateTime::parse_from_rfc3339)
            .transpose()
            .map_err(|_| "强制更新日期无效")?
            .map(|date| date.with_timezone(&Utc))
            .filter(|_| {
                manifest.is_some_and(|m| is_newer(&m.min_supported_version, CLIENT_VERSION))
            });
        match channel {
            "stable" => self.stable_deadline = deadline,
            "beta" => self.beta_deadline = deadline,
            _ => return Err("客户端更新渠道无效".into()),
        }
        if let Some(newer) = manifest.filter(|m| is_newer(&m.version, CLIENT_VERSION)) {
            self.report.available_version = Some(newer.version.clone());
            self.report.release_notes.clone_from(&newer.release_notes);
            if !download {
                self.report.state = "available".into();
                self.report.message = "发现新版本".into();
            }
        } else {
            self.report.state = "current".into();
            self.report.message = "当前已是最新版本".into();
        }
        Ok(())
    }

    fn fail(&mut self, error: String) {
        self.report.state = "error".into();
        self.report.message = error;
        self.report.ready = false;
        self.report.installer_path = None;
        self.report.sha256 = None;
        self.report.progress = 0;
    }
}

fn updates() -> std::sync::MutexGuard<'static, Updates> {
    static UPDATES: OnceLock<Mutex<Updates>> = OnceLock::new();
    UPDATES
        .get_or_init(|| {
            Mutex::new(Updates {
                report: ClientUpdate {
                    current_version: CLIENT_DISPLAY_VERSION.into(),
                    state: "idle".into(),
                    ..Default::default()
                },
                ..Default::default()
            })
        })
        .lock()
        .expect("update state poisoned")
}

pub(super) fn current_client_update() -> ClientUpdate {
    updates().observed(Utc::now())
}

#[derive(Deserialize)]
struct ClientReleaseResponse {
    available: bool,
    manifest: Option<Manifest>,
    download: Option<String>,
}

fn is_newer(candidate: &str, current: &str) -> bool {
    match (
        semver::Version::parse(candidate),
        semver::Version::parse(current),
    ) {
        (Ok(candidate), Ok(current)) => candidate.cmp_precedence(&current).is_gt(),
        _ => false,
    }
}

fn fetch_release(master: &str, channel: &str) -> Result<Option<(Manifest, String)>, String> {
    let mut response = control_agent()
        .get(&format!(
            "{master}/v1/client/releases/{channel}/latest?platform=windows&arch=x64"
        ))
        .call()
        .map_err(|e| format!("更新检查失败：{e}"))?;
    if response.status() != 200 {
        return Err(format!("更新检查失败：HTTP {}", response.status()));
    }
    let metadata = response
        .body_mut()
        .with_config()
        .limit(256 * 1024)
        .read_json::<ClientReleaseResponse>()
        .map_err(|e| format!("更新清单响应无效：{e}"))?;
    if !metadata.available {
        if metadata.manifest.is_some() || metadata.download.is_some() {
            return Err("更新清单状态与内容不符".into());
        }
        return Ok(None);
    }
    let manifest = metadata.manifest.ok_or("更新清单缺少版本信息")?;
    manifest.verify(
        include_str!("../../config/client-update-public-key.txt"),
        channel,
    )?;
    let path = format!(
        "/v1/client/releases/{channel}/{}/download",
        manifest.version
    );
    if metadata.download.as_deref() != Some(&path) {
        return Err("更新下载地址无效".into());
    }
    Ok(Some((manifest, format!("{master}{path}"))))
}

fn run_update(channel: &str, download: bool) -> Result<(), String> {
    let release = fetch_release(&control_plane_url()?, channel)?;
    updates().set_release(
        channel,
        release.as_ref().map(|(manifest, _)| manifest),
        download,
    )?;
    let Some((manifest, url)) = release else {
        return Ok(());
    };
    if download && is_newer(&manifest.version, CLIENT_VERSION) {
        let installer = files::download(&url, &manifest, |progress| {
            updates().report.progress = progress
        })?;
        let mut state = updates();
        let report = &mut state.report;
        report.state = "ready".into();
        report.progress = 100;
        report.ready = true;
        report.installer_path = Some(installer);
        report.sha256 = Some(manifest.sha256);
        report.message = format!("版本 {} 已下载完成，断开连接后即可安装", manifest.version);
    }
    Ok(())
}

pub(super) fn start_update(channel: String, download: bool) -> Result<(), String> {
    if !matches!(channel.as_str(), "stable" | "beta") {
        return Err("客户端更新渠道无效".into());
    }
    updates().begin(download)?;
    std::thread::Builder::new()
        .name("client-update".into())
        .spawn(move || {
            if let Err(error) = run_update(&channel, download) {
                updates().fail(error);
            }
        })
        .map_err(|error| {
            let message = format!("无法启动更新任务：{error}");
            updates().fail(message.clone());
            message
        })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn release() -> Manifest {
        Manifest {
            product: "pmman-network-client".into(),
            channel: "stable".into(),
            platform: "windows".into(),
            arch: "x64".into(),
            version: "99999.0.0".into(),
            min_supported_version: "99999.0.0".into(),
            mandatory_after: Some("2030-01-02T08:00:00+08:00".into()),
            installer_file: "99999.0.0/update.exe".into(),
            size: 1,
            sha256: "a".repeat(64),
            signature: String::new(),
            published_at: "2026-01-01T00:00:00Z".into(),
            release_notes: vec!["new".into()],
        }
    }

    #[test]
    fn crossing_deadline_between_polls_blocks_connect_and_transient_failure_does_not_clear_it() {
        let mut state = Updates::default();
        let deadline = "2030-01-02T00:00:00Z".parse::<DateTime<Utc>>().unwrap();
        state.begin(false).unwrap();
        assert!(state.begin(true).is_err());
        state
            .set_release("stable", Some(&release()), false)
            .unwrap();
        assert!(
            !state
                .observed(deadline - chrono::Duration::seconds(1))
                .mandatory
        );
        assert!(state.observed(deadline).mandatory);
        state.begin(false).unwrap();
        state.fail("network".into());
        assert!(state.observed(deadline).mandatory);
        state.begin(false).unwrap();
        state.set_release("beta", None, false).unwrap();
        assert!(state.observed(deadline).mandatory);
        state.begin(false).unwrap();
        state.set_release("stable", None, false).unwrap();
        assert!(!state.observed(deadline).mandatory);
    }

    #[test]
    fn replace_download_recomputes_floor_and_never_reuses_an_earlier_ready_package() {
        let now = "2031-01-01T00:00:00Z".parse().unwrap();
        let mut state = Updates::default();
        state.report.state = "ready".into();
        state.report.installer_path = Some("previous".into());
        state.report.sha256 = Some("old".into());
        state.report.progress = 100;
        state.report.ready = true;
        state.begin(true).unwrap();
        let actual = state.observed(now);
        assert!(!actual.ready && actual.installer_path.is_none() && actual.sha256.is_none());
        assert_eq!(actual.progress, 0);
        state.set_release("stable", Some(&release()), true).unwrap();
        assert!(state.observed(now).mandatory);
        state.fail("interrupted".into());
        assert_eq!(state.report.progress, 0);
        let mut changed = release();
        changed.mandatory_after = Some("bad".into());
        assert!(state.set_release("stable", Some(&changed), false).is_err());
        assert!(state.observed(now).mandatory);
        changed.mandatory_after = release().mandatory_after;
        changed.min_supported_version = CLIENT_VERSION.into();
        state.set_release("stable", Some(&changed), false).unwrap();
        assert!(!state.observed(now).mandatory);
        assert!(!is_newer("1.0.0+abc", "1.0.0"));
        assert!(is_newer("1.0.0", "1.0.0-rc.1"));
    }
}
