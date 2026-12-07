//! Safe, checksum-verified, architecture-checked self-update staging and health marker.
//!
//! Unprivileged `astermon-node` only writes under `state_dir` (`staged/astermon-node`
//! and `pending-update.json`). A separate root-owned systemd path/service unit
//! (`astermon-node-update.path` + `astermon-node-update.service`) performs the atomic
//! `.prev` backup, binary swap, service restart, and automatic rollback if `healthy-version`
//! is not written within the configured timeout (default 60s).

use std::{
    fs,
    io::{Read, Seek, SeekFrom},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
};

use astermon_proto::protocol::is_semver_newer;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::state::NodeStateStore;

pub const DEFAULT_ROLLBACK_TIMEOUT_SECS: u64 = 60;

/// Check whether the root self-update helper script and systemd units are installed
/// and (optionally) whether `<service_name>-update.path` is active.
pub fn check_self_update_helper_ready(
    install_dir: &Path,
    unit_dir: &Path,
    service_name: &str,
    check_systemd: bool,
) -> bool {
    let helper = install_dir.join("apply-node-update.sh");
    let helper_ok = match fs::metadata(&helper) {
        Ok(m) => m.is_file() && (m.permissions().mode() & 0o111 != 0),
        Err(_) => false,
    };
    if !helper_ok {
        return false;
    }
    let path_unit = unit_dir.join(format!("{service_name}-update.path"));
    let svc_unit = unit_dir.join(format!("{service_name}-update.service"));
    if !path_unit.is_file() || !svc_unit.is_file() {
        return false;
    }
    if !check_systemd {
        return true;
    }
    Command::new("systemctl")
        .args([
            "is-active",
            "--quiet",
            &format!("{service_name}-update.path"),
        ])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Detect whether the self-update helper and systemd units are installed and active
/// on this host. Supports `ASTERMON_NODE_SELF_UPDATE_HELPER_READY=1|0` for tests.
pub fn is_self_update_helper_ready() -> bool {
    if let Ok(val) = std::env::var("ASTERMON_NODE_SELF_UPDATE_HELPER_READY") {
        let v = val.trim().to_ascii_lowercase();
        if v == "1" || v == "true" {
            return true;
        }
        if v == "0" || v == "false" {
            return false;
        }
    }
    let install_dir = std::env::var_os("ASTERMON_NODE_INSTALL_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        })
        .unwrap_or_else(|| PathBuf::from("/opt/astermon-node"));
    let unit_dir = std::env::var_os("ASTERMON_NODE_UNIT_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/etc/systemd/system"));
    let service_name =
        std::env::var("ASTERMON_NODE_SERVICE_NAME").unwrap_or_else(|_| "astermon-node".to_string());
    check_self_update_helper_ready(&install_dir, &unit_dir, &service_name, true)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingUpdate {
    pub version: String,
    pub sha256: String,
    pub binary_sha256: String,
    pub staged_binary: String,
    pub previous_version: String,
    pub rollback_timeout_secs: u64,
    pub requested_at_ms: i64,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    hex::encode(digest)
}

pub fn write_healthy_version(store: &NodeStateStore, version: &str) -> Result<(), String> {
    let dest = store.state_dir().join("healthy-version");
    let tmp = store.state_dir().join("healthy-version.tmp");
    fs::write(&tmp, format!("{version}\n")).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    fs::rename(&tmp, &dest).map_err(|e| format!("rename {}: {e}", dest.display()))?;
    Ok(())
}

/// Verify an ELF64 static musl binary for `expected_arch` (`"x86_64"` or `"aarch64"`).
pub fn verify_static_musl_elf(path: &Path, expected_arch: &str) -> Result<(), String> {
    let meta = fs::symlink_metadata(path).map_err(|e| format!("stat {}: {e}", path.display()))?;
    if !meta.file_type().is_file() {
        return Err(format!("{} is not a regular file", path.display()));
    }
    let mut f = fs::File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let mut ehdr = [0u8; 64];
    f.read_exact(&mut ehdr)
        .map_err(|e| format!("read ELF header {}: {e}", path.display()))?;
    if &ehdr[0..4] != b"\x7fELF" {
        return Err("staged binary is not an ELF executable".to_string());
    }
    if ehdr[4] != 2 || ehdr[5] != 1 {
        return Err("staged binary must be 64-bit little-endian ELF".to_string());
    }
    let e_machine = u16::from_le_bytes([ehdr[18], ehdr[19]]);
    let expected_machine = match expected_arch {
        "x86_64" => 62u16,
        "aarch64" => 183u16,
        other => return Err(format!("unsupported target arch '{other}'")),
    };
    if e_machine != expected_machine {
        return Err(format!(
            "architecture mismatch: expected {expected_arch} (e_machine={expected_machine}), got e_machine={e_machine}"
        ));
    }

    let e_phoff = u64::from_le_bytes(ehdr[32..40].try_into().unwrap());
    let e_phentsize = u16::from_le_bytes([ehdr[54], ehdr[55]]) as usize;
    let e_phnum = u16::from_le_bytes([ehdr[56], ehdr[57]]) as usize;
    if e_phentsize < 56 || e_phnum == 0 || e_phnum > 128 {
        return Err("invalid ELF program header table".to_string());
    }
    f.seek(SeekFrom::Start(e_phoff))
        .map_err(|e| format!("seek ELF phdrs: {e}"))?;
    let mut phdr = vec![0u8; e_phentsize];
    for _ in 0..e_phnum {
        f.read_exact(&mut phdr)
            .map_err(|e| format!("read ELF phdr: {e}"))?;
        let p_type = u32::from_le_bytes([phdr[0], phdr[1], phdr[2], phdr[3]]);
        if p_type == 3 {
            // PT_INTERP indicates a dynamically linked binary, not static musl.
            return Err("staged binary is dynamically linked (PT_INTERP present); static musl binary required".to_string());
        }
    }
    Ok(())
}

/// Verify tarball SHA-256, archive contents, static musl ELF architecture, and `--version`,
/// then stage the binary and write `pending-update.json` atomically.
pub fn verify_and_stage_tarball(
    store: &NodeStateStore,
    target_version: &str,
    expected_sha256: &str,
    expected_arch: &str,
    running_version: &str,
    tarball_bytes: &[u8],
    now_ms: i64,
) -> Result<PendingUpdate, String> {
    if !is_semver_newer(target_version, running_version)? {
        return Err(format!(
            "refusing update: target version '{target_version}' is not newer than running '{running_version}'"
        ));
    }

    let actual_sha = sha256_hex(tarball_bytes);
    let expected_norm = expected_sha256.trim().to_ascii_lowercase();
    if actual_sha != expected_norm {
        return Err(format!(
            "tarball sha256 mismatch: expected {expected_norm}, got {actual_sha}"
        ));
    }

    let stage_root = store.state_dir().join("update-staging");
    if stage_root.exists() {
        let _ = fs::remove_dir_all(&stage_root);
    }
    fs::create_dir_all(&stage_root)
        .map_err(|e| format!("cannot create {}: {e}", stage_root.display()))?;

    let tb_path = stage_root.join("update.tar.gz");
    fs::write(&tb_path, tarball_bytes)
        .map_err(|e| format!("cannot write {}: {e}", tb_path.display()))?;

    let extract_dir = stage_root.join("extracted");
    fs::create_dir_all(&extract_dir)
        .map_err(|e| format!("cannot create {}: {e}", extract_dir.display()))?;

    let out = Command::new("tar")
        .args([
            "-xzf",
            &tb_path.to_string_lossy(),
            "-C",
            &extract_dir.to_string_lossy(),
            "--no-same-owner",
            "--no-same-permissions",
        ])
        .output()
        .map_err(|e| format!("failed to run tar: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "tar extraction failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }

    let extracted_bin = find_node_binary(&extract_dir)?;
    verify_static_musl_elf(&extracted_bin, expected_arch)?;

    let ver_out = Command::new(&extracted_bin)
        .arg("--version")
        .output()
        .map_err(|e| format!("failed to execute staged binary --version: {e}"))?;
    if !ver_out.status.success() {
        return Err(format!(
            "staged binary --version failed: {}",
            String::from_utf8_lossy(&ver_out.stderr).trim()
        ));
    }
    let ver_stdout = String::from_utf8_lossy(&ver_out.stdout);
    let reported_ver = parse_cli_version(&ver_stdout)?;
    if reported_ver != target_version {
        return Err(format!(
            "staged binary version mismatch: expected '{target_version}', binary reported '{reported_ver}'"
        ));
    }
    if !is_semver_newer(&reported_ver, running_version)? {
        return Err(format!(
            "staged binary version '{reported_ver}' is not newer than running '{running_version}'"
        ));
    }

    let staged_dir = store.state_dir().join("staged");
    fs::create_dir_all(&staged_dir)
        .map_err(|e| format!("cannot create {}: {e}", staged_dir.display()))?;
    let staged_bin_tmp = staged_dir.join("astermon-node.tmp");
    let staged_bin = staged_dir.join("astermon-node");
    fs::copy(&extracted_bin, &staged_bin_tmp)
        .map_err(|e| format!("copy staged binary failed: {e}"))?;
    fs::set_permissions(&staged_bin_tmp, fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("chmod staged binary failed: {e}"))?;
    fs::rename(&staged_bin_tmp, &staged_bin)
        .map_err(|e| format!("rename staged binary failed: {e}"))?;
    let staged_bin_bytes =
        fs::read(&staged_bin).map_err(|e| format!("read staged binary failed: {e}"))?;
    let binary_sha256 = sha256_hex(&staged_bin_bytes);

    let _ = fs::remove_dir_all(&stage_root);

    let pending = PendingUpdate {
        version: target_version.to_string(),
        sha256: expected_norm,
        binary_sha256,
        staged_binary: staged_bin.display().to_string(),
        previous_version: running_version.to_string(),
        rollback_timeout_secs: std::env::var("ASTERMON_UPDATE_ROLLBACK_SECS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(DEFAULT_ROLLBACK_TIMEOUT_SECS),
        requested_at_ms: now_ms,
    };
    let pending_json = serde_json::to_vec_pretty(&pending).map_err(|e| e.to_string())?;
    let pending_tmp = store.state_dir().join("pending-update.json.tmp");
    let pending_dest = store.state_dir().join("pending-update.json");
    fs::write(&pending_tmp, pending_json)
        .map_err(|e| format!("write pending-update.json.tmp: {e}"))?;
    fs::set_permissions(&pending_tmp, fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("chmod pending-update.json.tmp: {e}"))?;
    fs::rename(&pending_tmp, &pending_dest)
        .map_err(|e| format!("rename pending-update.json: {e}"))?;

    Ok(pending)
}

fn find_node_binary(extract_dir: &Path) -> Result<PathBuf, String> {
    let direct = extract_dir.join("astermon-node");
    if direct.exists() {
        return Ok(direct);
    }
    let entries = fs::read_dir(extract_dir).map_err(|e| format!("read extract dir: {e}"))?;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            let candidate = p.join("astermon-node");
            if candidate.exists() {
                return Ok(candidate);
            }
        }
    }
    Err("archive does not contain astermon-node binary".to_string())
}

fn parse_cli_version(stdout: &str) -> Result<String, String> {
    let trimmed = stdout.trim();
    let tok = trimmed
        .split_whitespace()
        .last()
        .ok_or_else(|| format!("empty --version output: '{trimmed}'"))?;
    Ok(tok.trim_start_matches('v').to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_self_update_helper_ready_requires_executable_helper_and_both_units() {
        let base = std::env::temp_dir().join(format!("astermon-su-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let install_dir = base.join("opt");
        let unit_dir = base.join("units");
        fs::create_dir_all(&install_dir).unwrap();
        fs::create_dir_all(&unit_dir).unwrap();

        // Missing everything -> false
        assert!(!check_self_update_helper_ready(
            &install_dir,
            &unit_dir,
            "astermon-node",
            false
        ));

        // Non-executable helper + units -> false
        let helper = install_dir.join("apply-node-update.sh");
        fs::write(&helper, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&helper, fs::Permissions::from_mode(0o644)).unwrap();
        fs::write(unit_dir.join("astermon-node-update.path"), "[Path]\n").unwrap();
        fs::write(unit_dir.join("astermon-node-update.service"), "[Service]\n").unwrap();
        assert!(!check_self_update_helper_ready(
            &install_dir,
            &unit_dir,
            "astermon-node",
            false
        ));

        // Executable helper + both units -> true
        fs::set_permissions(&helper, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(check_self_update_helper_ready(
            &install_dir,
            &unit_dir,
            "astermon-node",
            false
        ));
        let _ = fs::remove_dir_all(&base);
    }
}
