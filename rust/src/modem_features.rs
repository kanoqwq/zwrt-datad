//! Fixed U50 Pro EFS recipes. Never run at boot or from a cloud/control action.
use crate::efs::{
    DeleteRequest, DirectoryRequest, Efs, Error, ExclusiveEfs, Operation, Output, ReadQuery,
    WriteRequest,
};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

#[derive(Clone, Serialize)]
pub struct Feature {
    pub id: u8,
    pub key: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub group: &'static str,
    pub path: String,
    pub hex: String,
    pub experimental_path: bool,
    pub restore_only: bool,
}
pub fn catalog() -> Vec<Feature> {
    let rows = [
        (
            "cap_control_dl_256qam",
            "5G 下载优化（256QAM）",
            "010100".into(),
        ),
        (
            "cap_csi_rs_32_port_control",
            "5G 信道测量优化（32 端口 CSI-RS）",
            format!("010100ffffff{}", "00".repeat(189)),
        ),
        (
            "cap_limit_rf_mimo",
            "5G 多天线优化（MIMO）",
            "00".repeat(44),
        ),
        (
            "cap_disable_ul_256qam",
            "5G 上传优化（256QAM）",
            "010100".into(),
        ),
        (
            "cap_srs_carrier_switch_per_plmn_control_v2",
            "多载波上行探测优化（SRS）",
            format!("01ffffff0101{}", "00".repeat(1270)),
        ),
        ("q_rxlevmin_custom", "弱信号驻网优化", "4b000000".into()),
        // New ID for the verified uppercase path and signed 32-bit format.
        // -75 is in 2 dB units; the modem still takes max(local, broadcast).
        ("rxlevmin_threshold", "弱信号选网优化", "b5ffffff".into()),
        // Keep the OLD path and value for recovery only. ID 8 backups were
        // created for this lowercase path: never redirect them to uppercase RRC.
        ("rxlevmin_threshold", "旧版弱网配置（仅恢复）", "4b".into()),
    ];
    rows.into_iter()
        // Keep existing IDs stable: retired IDs 6 and 9 must not be reused.
        .zip([1, 2, 3, 4, 5, 7, 10, 8])
        .map(|((key, label, hex), id)| Feature {
            id,
            key,
            label,
            description: match id {
                1 => "下行高阶调制优化配置，用于设备的 256QAM 能力上报；实际调度由网络决定。",
                2 => "信道测量优化配置，供基站进行波束选择与多天线调度。",
                3 => "恢复多天线默认能力配置，用于 MIMO 能力上报与空间层调度。",
                4 => "恢复上行 256QAM 默认能力配置；实际调度由网络决定。",
                5 => "上行探测优化配置，按运营商设置 SRS 载波切换，供基站测量信道。",
                7 => "自定义弱信号驻网门限 −150 dBm；不改变硬件接收灵敏度。",
                10 => "本地选网门限 −150 dBm；最终取本地与网络广播门限中较高的值，不覆盖网络要求。",
                _ => "旧版路径和格式不匹配，仅保留恢复原配置或移除旧文件的操作。",
            },
            hex,
            group: if id <= 5 { "NR RRC" } else { "弱信号优化" },
            path: format!(
                "/nv/item_files/modem/nr5g/{}/{key}",
                if id <= 5 || id == 10 { "RRC" } else { "rrc" }
            ),
            experimental_path: false,
            restore_only: id == 8,
        })
        .collect()
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    #[serde(default)]
    pub ids: Vec<u8>,
    #[serde(default)]
    pub all: bool,
    #[serde(default)]
    pub mirror_sim2: bool,
}
impl Request {
    pub fn validate(&self, restore: bool) -> Result<Vec<u8>, Error> {
        if self.mirror_sim2 || (self.all && (!restore || !self.ids.is_empty())) {
            return Err(fault(
                StatusCode::BAD_REQUEST,
                "invalid_parameter",
                "U50 Pro is single-SIM; invalid all/mirror_sim2 option",
            ));
        }
        let ids = if self.all {
            catalog().iter().map(|f| f.id).collect()
        } else {
            self.ids.clone()
        };
        let unique: std::collections::BTreeSet<_> = ids.iter().collect();
        if ids.is_empty()
            || ids.len() > 8
            || unique.len() != ids.len()
            || ids.iter().any(|id| {
                !catalog()
                    .iter()
                    .any(|f| f.id == *id && (restore || !f.restore_only))
            })
        {
            return Err(fault(
                StatusCode::BAD_REQUEST,
                "invalid_parameter",
                "ids must contain distinct supported feature IDs; retired features are restore-only",
            ));
        }
        Ok(ids)
    }
}
fn fault(status: StatusCode, code: &str, message: &str) -> Error {
    Error::new(status, code, message)
}
fn storage() -> Error {
    fault(
        StatusCode::INTERNAL_SERVER_ERROR,
        "modem_feature_storage",
        "private modem-feature backup unavailable",
    )
}
fn mismatch() -> Error {
    fault(
        StatusCode::BAD_GATEWAY,
        "modem_feature_verify",
        "EFS readback content or length mismatch",
    )
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Backup {
    version: u8,
    original: Option<String>,
    active: bool,
    pending: bool,
}
struct Backups(PathBuf);
impl Backups {
    fn new(data_dir: &Path) -> Result<Self, Error> {
        // All ancestors under data_dir must be real, root/daemon-owned private directories.
        let mut directory = data_dir.to_path_buf();
        for part in ["", "modem-feature", "backup"] {
            if !part.is_empty() {
                directory.push(part);
            }
            match fs::DirBuilder::new().mode(0o700).create(&directory) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(_) => return Err(storage()),
            }
            let m = fs::symlink_metadata(&directory).map_err(|_| storage())?;
            if !m.is_dir() || m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o077 != 0 {
                return Err(storage());
            }
        }
        Ok(Self(directory))
    }
    fn load(&self, id: u8) -> Result<Option<Backup>, Error> {
        let file = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(self.0.join(format!("{id}.json")))
        {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(storage()),
        };
        let m = file.metadata().map_err(|_| storage())?;
        if !m.is_file()
            || m.uid() != unsafe { libc::geteuid() }
            || m.mode() & 0o077 != 0
            || m.len() > 70000
        {
            return Err(storage());
        }
        let mut bytes = Vec::new();
        file.take(70001)
            .read_to_end(&mut bytes)
            .map_err(|_| storage())?;
        let backup: Backup = serde_json::from_slice(&bytes).map_err(|_| storage())?;
        if backup.version != 1
            || backup.original.as_ref().is_some_and(|s| {
                s.len() > crate::efs::MAX_WRITE * 2
                    || s.len() % 2 != 0
                    || !s.bytes().all(|b| b.is_ascii_hexdigit())
            })
        {
            return Err(storage());
        }
        Ok(Some(backup))
    }
    fn save(&self, id: u8, backup: &Backup) -> Result<(), Error> {
        let temporary = self
            .0
            .join(format!(".{id}-{:016x}.tmp", rand::random::<u64>()));
        let result = (|| {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
                .open(&temporary)
                .map_err(|_| storage())?;
            file.write_all(&serde_json::to_vec(backup).map_err(|_| storage())?)
                .map_err(|_| storage())?;
            file.sync_all().map_err(|_| storage())?;
            fs::rename(&temporary, self.0.join(format!("{id}.json"))).map_err(|_| storage())?;
            fs::File::open(&self.0)
                .and_then(|f| f.sync_all())
                .map_err(|_| storage())
        })();
        let _ = fs::remove_file(&temporary);
        result
    }
}
async fn read(efs: &ExclusiveEfs, feature: &Feature) -> Result<Option<String>, Error> {
    let output = efs
        .execute(Operation::Read(ReadQuery {
            path: feature.path.clone(),
            length: Some(crate::efs::MAX_WRITE as u32 + 1),
            offset: Some(0),
        }))
        .await;
    match output {
        Err(e) if e.status == StatusCode::NOT_FOUND => Ok(None),
        Err(e) => Err(e),
        Ok(Output::Json(v)) => {
            let data = &v["data"];
            let hex = data["hex"].as_str().ok_or_else(mismatch)?;
            if hex.len() > crate::efs::MAX_WRITE * 2
                || hex.len() % 2 != 0
                || !hex.bytes().all(|b| b.is_ascii_hexdigit())
                || data["eof"] != true
                || data["bytes"].as_u64() != Some((hex.len() / 2) as u64)
            {
                return Err(mismatch());
            }
            Ok(Some(hex.to_ascii_lowercase()))
        }
        _ => Err(mismatch()),
    }
}
async fn directory_exists(efs: &ExclusiveEfs, path: &str) -> Result<bool, Error> {
    match efs.execute(Operation::Stat(path.into())).await {
        Err(e) if e.status == StatusCode::NOT_FOUND => Ok(false),
        Err(e) => Err(e),
        Ok(Output::Json(v))
            if v["data"]["type"] == "directory"
                && v["data"]["mode"]
                    .as_u64()
                    .is_some_and(|m| m & 0o170000 == 0o040000) =>
        {
            Ok(true)
        }
        _ => Err(fault(
            StatusCode::FORBIDDEN,
            "modem_feature_directory",
            "feature parent is not a verified directory",
        )),
    }
}

async fn ensure_parent(efs: &ExclusiveEfs, feature: &Feature) -> Result<(), Error> {
    // Only fixed catalog paths may create directories. Never create ancestors
    // outside this feature subtree or weaken the worker's guarded path checks.
    if !catalog()
        .iter()
        .any(|f| f.id == feature.id && f.path == feature.path)
    {
        return Err(mismatch());
    }
    let anchor = "/nv/item_files/modem";
    if !directory_exists(efs, anchor).await? {
        return Err(fault(
            StatusCode::NOT_FOUND,
            "modem_feature_directory",
            "modem EFS parent does not exist",
        ));
    }
    let parent = feature.path.rsplit_once('/').ok_or_else(mismatch)?.0;
    let relative = parent
        .strip_prefix(&format!("{anchor}/"))
        .ok_or_else(mismatch)?;
    let mut path = anchor.to_owned();
    for part in relative.split('/') {
        path.push('/');
        path.push_str(part);
        if directory_exists(efs, &path).await? {
            continue;
        }
        efs.execute(Operation::Mkdir(DirectoryRequest {
            path: path.clone(),
            mode: Some("0755".into()),
        }))
        .await?;
        if !directory_exists(efs, &path).await? {
            return Err(mismatch());
        }
    }
    Ok(())
}

async fn replace(efs: &ExclusiveEfs, feature: &Feature, target: Option<&str>) -> Result<(), Error> {
    // Absence is itself the verified restore target. In particular, a missing
    // parent directory must not turn a no-op restore into a guarded unlink error.
    if target.is_none() && read(efs, feature).await?.is_none() {
        return Ok(());
    }
    match target {
        Some(hex) => {
            ensure_parent(efs, feature).await?;
            efs.execute(Operation::Write(WriteRequest {
                path: feature.path.clone(),
                hex: hex.into(),
                offset: None,
            }))
            .await?;
        }
        None => match efs
            .execute(Operation::Delete(DeleteRequest {
                path: feature.path.clone(),
                directory: false,
            }))
            .await
        {
            Ok(_) => {}
            Err(e) if e.status == StatusCode::NOT_FOUND => {}
            Err(e) => return Err(e),
        },
    }
    if read(efs, feature).await?.as_deref() != target {
        return Err(mismatch());
    }
    Ok(())
}
pub async fn state(efs: &Efs, data_dir: PathBuf) -> Result<Value, Error> {
    require_worker(efs)?;
    efs.exclusive(move |efs| async move {
        let backups = Backups::new(&data_dir)?;
        let mut rows = Vec::new();
        for feature in catalog() {
            let backup = backups.load(feature.id)?;
            let mut row = json!({"id":feature.id,"backup":backup.as_ref().is_some_and(|b| b.original.is_some()),"managed":backup.is_some(),"recovery_required":backup.as_ref().is_some_and(|b| b.pending)});
            match read(&efs, &feature).await {
                Ok(content) => {
                    row["state"] = json!(if content.is_none() { "absent" } else if content.as_deref() == Some(feature.hex.as_str()) { "applied" } else if backup.as_ref().is_some_and(|b| !b.active && b.original == content) { "backup_restored" } else { "other" });
                    row["drift"] = json!(backup.as_ref().is_some_and(|b| b.pending || if b.active { content.as_deref() != Some(feature.hex.as_str()) } else { content != b.original }));
                },
                Err(e) => { row["state"] = json!("error"); row["error"] = e.body["error"].clone(); },
            }
            rows.push(row);
        }
        Ok(json!({"ok":true,"items":rows}))
    }).await
}
pub async fn change(
    efs: &Efs,
    data_dir: PathBuf,
    ids: Vec<u8>,
    restore: bool,
) -> Result<Value, Error> {
    require_worker(efs)?;
    efs.exclusive(move |efs| async move {
        let backups = Backups::new(&data_dir)?;
        let mut results = Vec::new();
        for id in ids {
            let feature = catalog()
                .into_iter()
                .find(|f| f.id == id)
                .ok_or_else(mismatch)?;
            let result = change_one(&efs, &backups, &feature, restore).await;
            match result {
                Ok(result) => results.push(result),
                Err(mut e) => {
                    e.body["results"] = json!(results);
                    e.body["failed_id"] = json!(id);
                    e.body["reboot_required"] = json!(true);
                    return Err(e);
                }
            }
        }
        Ok(json!({"ok":true,"results":results,"reboot_required":true}))
    })
    .await
}
fn require_worker(efs: &Efs) -> Result<(), Error> {
    if efs.status()["available"].as_bool() != Some(true) {
        return Err(fault(
            StatusCode::SERVICE_UNAVAILABLE,
            "efs_unavailable",
            "EFS worker is not available in this build",
        ));
    }
    Ok(())
}
async fn change_one(
    efs: &ExclusiveEfs,
    backups: &Backups,
    feature: &Feature,
    restore: bool,
) -> Result<Value, Error> {
    if !restore && feature.restore_only {
        return Err(fault(
            StatusCode::BAD_REQUEST,
            "modem_feature_restore_only",
            "retired feature may only be restored",
        ));
    }
    let previous_record = backups.load(feature.id)?;
    if !restore && previous_record.as_ref().is_some_and(|b| b.pending) {
        return Err(fault(
            StatusCode::CONFLICT,
            "modem_feature_recovery_required",
            "previous operation was interrupted; restore this feature first",
        ));
    }
    let before = read(efs, feature).await?;
    // Matching a recipe does not establish ownership: factory or third-party
    // content can have exactly the same bytes. Never delete an existing file
    // without a journal recording whether it existed before our first apply.
    if restore && previous_record.is_none() && before.is_some() {
        return Err(fault(
            StatusCode::CONFLICT,
            "modem_feature_unmanaged",
            "existing EFS content has no original record; left unchanged, inspect it in EFS manager first",
        ));
    }
    let mut record = previous_record
        .clone()
        .filter(|b| b.active || b.pending)
        .unwrap_or(Backup {
            version: 1,
            original: before.clone(),
            active: false,
            pending: false,
        });
    // Without a prior journal, only verified absence may be restored as a no-op.
    let target = if restore {
        previous_record.as_ref().and_then(|b| b.original.clone())
    } else {
        Some(feature.hex.clone())
    };
    record.pending = true;
    backups.save(feature.id, &record)?; // Durable original + intent BEFORE touching EFS.
    if let Err(mut e) = replace(efs, feature, target.as_deref()).await {
        let rollback = replace(efs, feature, before.as_deref()).await;
        e.body["recovery"] = json!({"verified":rollback.is_ok(),"error":rollback.as_ref().err().map(|err| &err.body)});
        if rollback.is_ok() {
            let prior = previous_record.unwrap_or(Backup {
                version: 1,
                original: before,
                active: false,
                pending: false,
            });
            if let Err(storage_error) = backups.save(feature.id, &prior) {
                e.body["journal_error"] = storage_error.body;
            }
        }
        return Err(e);
    }
    // Preserve the original through repeated apply calls, and expose interrupted commits.
    if restore && previous_record.is_none() {
        record.original = None;
    }
    record.pending = false;
    record.active = !restore;
    backups.save(feature.id, &record)?;
    Ok(
        json!({"id":feature.id,"state":if !restore {"applied"} else if target.is_some() {"backup_restored"} else {"default"}}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fixed_recipes_match_sdx62_firmware_layouts() {
        let rows = catalog();
        assert_eq!(
            rows.iter().map(|f| f.hex.len() / 2).collect::<Vec<_>>(),
            [3, 195, 44, 3, 1276, 4, 4, 1]
        );
        assert!(rows[1].hex.starts_with("010100ffffff"));
        assert!(rows[4].hex.starts_with("01ffffff0101"));
        assert_eq!(
            rows.iter()
                .map(|f| &f.path)
                .collect::<std::collections::BTreeSet<_>>()
                .len(),
            8
        );
        for f in &rows {
            assert!(!f.path.contains("//"));
            assert_eq!(f.path.contains("/RRC/"), f.id <= 5 || f.id == 10);
        }
        assert_eq!(rows.iter().filter(|f| f.experimental_path).count(), 0);
        assert_eq!(rows.iter().filter(|f| !f.restore_only).count(), 7);
        assert_eq!(rows[5].hex, "4b000000");
        assert_eq!(rows[6].id, 10);
        assert_eq!(rows[6].hex, "b5ffffff");
        assert_eq!(
            rows[6].path,
            "/nv/item_files/modem/nr5g/RRC/rxlevmin_threshold"
        );
        assert!(rows[7].restore_only);
        assert_eq!(
            rows[7].path,
            "/nv/item_files/modem/nr5g/rrc/rxlevmin_threshold"
        );
    }
    #[test]
    fn rejects_ambiguous_or_unsupported_requests() {
        for value in [
            json!({"ids":[]}),
            json!({"ids":[1,1]}),
            json!({"ids":[11]}),
            json!({"ids":[6]}),
            json!({"ids":[9]}),
            json!({"ids":[8]}),
            json!({"ids":[1],"mirror_sim2":true}),
            json!({"ids":[1],"all":true}),
        ] {
            let r: Request = serde_json::from_value(value).unwrap();
            assert!(r.validate(false).is_err());
        }
        assert!(serde_json::from_value::<Request>(json!({"ids":[1],"path":"/"})).is_err());
        assert_eq!(
            serde_json::from_value::<Request>(json!({"ids":[8]}))
                .unwrap()
                .validate(true)
                .unwrap(),
            vec![8]
        );
        assert_eq!(
            serde_json::from_value::<Request>(json!({"all":true}))
                .unwrap()
                .validate(true)
                .unwrap()
                .len(),
            8
        );
    }
}
