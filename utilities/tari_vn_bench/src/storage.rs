//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

//! Durability and write throughput of the volume the node's data directory will live on.
//!
//! Two numbers decide whether storage is a problem, and both must be measured on the real volume —
//! not on `/tmp`, and not on the machine's boot disk if the data directory is elsewhere.
//!
//! * **fsync latency** is the floor under every RocksDB commit. It cannot be faked by the page cache: a sync only
//!   returns once the device says the data is durable. This is what separates an NVMe from a SATA SSD from a throttled
//!   network volume, and it is the number that decides whether committing a block fits inside a view.
//! * **Sequential write throughput** is what state sync and compaction run at. It decides how long a node takes to join
//!   a shard group or to recover, which is an availability property even though it is not a per-view one.
//!
//! Random-read IOPS is deliberately not measured here: without `O_DIRECT` or the ability to drop
//! the page cache — neither of which a benchmark can assume it may do — any figure produced would
//! be the page cache's, not the device's. Measure it with `fio` if the fsync result is marginal.

use std::{
    fs::{self, File, OpenOptions},
    io::{Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::Instant,
};

use anyhow::Context;
use serde::{Deserialize, Serialize};

use crate::stats::Sample;

/// Payload per sync. Small on purpose: this measures the round trip to durability, not bandwidth,
/// and a large write would blur the two.
const SYNC_PAYLOAD_BYTES: usize = 4096;
const SYNC_TRIALS: usize = 300;
const SYNC_TRIALS_QUICK: usize = 60;

/// Size of the sequential write test. Comfortably past any plausible write-back cache, so the
/// figure reported is the device's sustained rate rather than the rate at which it accepts data
/// into RAM.
const SEQ_WRITE_BYTES: u64 = 512 * 1024 * 1024;
const SEQ_WRITE_BYTES_QUICK: u64 = 128 * 1024 * 1024;
const SEQ_CHUNK_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageMeasurement {
    pub path: String,
    /// Filesystem backing `path`, when `/proc/mounts` identifies it. A `tmpfs` here invalidates the
    /// whole phase: it measures RAM, and a node's data directory must not live there.
    pub filesystem: Option<String>,
    /// Round trip to durability for a small write.
    pub fsync: Sample,
    pub sequential_write_mib_per_sec: f64,
    pub bytes_written: u64,
}

/// Confirms the storage phase can run before anything expensive happens.
///
/// The phase runs last but its prerequisites are knowable first, and a data directory that turns
/// out to be unwritable after several minutes of execution benchmarking wastes the whole run. So
/// this is called up front, and says what to do rather than surfacing a bare `os error 13`.
pub fn preflight(data_dir: &Path) -> anyhow::Result<()> {
    if let Err(e) = fs::create_dir_all(data_dir) {
        anyhow::bail!(
            "cannot create the storage benchmark directory {}: {e}\nCreate it with write access for this user, or \
             pass --data-dir pointing at a writable path on the same volume (check with `df -h {}`). The volume \
             matters: a fast root disk says nothing about a slow attached one. Use --skip-storage to run without it.",
            data_dir.display(),
            data_dir.display(),
        );
    }

    let probe = scratch_path(data_dir);
    if let Err(e) = File::create(&probe) {
        anyhow::bail!(
            "cannot write to the storage benchmark directory {}: {e}\nGive this user write access (`sudo chown $USER \
             {}`), or pass --data-dir pointing at a writable path on the same volume (check with `df -h {}`). Use \
             --skip-storage to run without it.",
            data_dir.display(),
            data_dir.display(),
            data_dir.display(),
        );
    }
    let _ignore = fs::remove_file(&probe);
    Ok(())
}

/// The single file every measurement here writes through. Named so it is recognisable as this
/// tool's leftover if a run is killed before it cleans up.
fn scratch_path(data_dir: &Path) -> PathBuf {
    data_dir.join(".tari-vn-bench.tmp")
}

/// Removes the benchmark scratch file on drop so an error mid-run (such as `ENOSPC` during the
/// 512 MiB sequential write) does not leave a large temporary file on the operator's data volume.
struct ScratchFileGuard(PathBuf);

impl Drop for ScratchFileGuard {
    fn drop(&mut self) {
        let _ignore = fs::remove_file(&self.0);
    }
}

pub fn measure(data_dir: &Path, quick: bool) -> anyhow::Result<StorageMeasurement> {
    let sync_trials = if quick { SYNC_TRIALS_QUICK } else { SYNC_TRIALS };
    let target_bytes = if quick { SEQ_WRITE_BYTES_QUICK } else { SEQ_WRITE_BYTES };
    measure_with(
        data_dir,
        target_bytes,
        |scratch| measure_fsync(scratch, sync_trials),
        |scratch| measure_sequential_write(scratch, target_bytes),
    )
}

fn measure_with<F, S>(
    data_dir: &Path,
    target_bytes: u64,
    fsync_fn: F,
    seq_write_fn: S,
) -> anyhow::Result<StorageMeasurement>
where
    F: FnOnce(&Path) -> anyhow::Result<Sample>,
    S: FnOnce(&Path) -> anyhow::Result<f64>,
{
    fs::create_dir_all(data_dir)
        .with_context(|| format!("creating storage benchmark directory {}", data_dir.display()))?;
    let scratch = scratch_path(data_dir);
    let _scratch_guard = ScratchFileGuard(scratch.clone());

    let filesystem = filesystem_for(data_dir);
    let fsync = fsync_fn(&scratch).with_context(|| format!("measuring fsync latency in {}", data_dir.display()))?;
    let sequential_write_mib_per_sec = seq_write_fn(&scratch)
        .with_context(|| format!("measuring sequential write throughput in {}", data_dir.display()))?;

    Ok(StorageMeasurement {
        path: data_dir.display().to_string(),
        filesystem,
        fsync,
        sequential_write_mib_per_sec,
        bytes_written: target_bytes,
    })
}

/// Times `write` + `sync_data` pairs, which is what RocksDB does to its write-ahead log on commit.
///
/// The write rotates across a pre-allocated region rather than appending, so the cost measured is
/// the sync itself and not the filesystem extending a file.
fn measure_fsync(path: &Path, trials: usize) -> anyhow::Result<Sample> {
    let mut file = OpenOptions::new().create(true).write(true).truncate(true).open(path)?;
    let payload = vec![0xA5u8; SYNC_PAYLOAD_BYTES];
    let region_blocks = 256u64;
    file.set_len(region_blocks * SYNC_PAYLOAD_BYTES as u64)?;
    file.sync_all()?;

    // Warm up: the first sync on a fresh file pays metadata work that no later one does.
    file.write_all(&payload)?;
    file.sync_data()?;

    let mut ms = Vec::with_capacity(trials);
    for i in 0..trials {
        file.seek(SeekFrom::Start((i as u64 % region_blocks) * SYNC_PAYLOAD_BYTES as u64))?;
        let started = Instant::now();
        file.write_all(&payload)?;
        file.sync_data()?;
        ms.push(started.elapsed().as_secs_f64() * 1000.0);
    }
    Ok(Sample::from_millis(ms))
}

/// Writes `target_bytes` sequentially and syncs at the end, reporting the sustained rate.
///
/// The final sync is inside the timed section on purpose: without it the figure is the rate at
/// which the page cache accepted the data, which on any machine with free RAM is not a disk
/// measurement at all.
fn measure_sequential_write(path: &Path, target_bytes: u64) -> anyhow::Result<f64> {
    let mut file = File::create(path)?;
    let chunk = vec![0x5Au8; SEQ_CHUNK_BYTES];

    let started = Instant::now();
    let mut written = 0u64;
    while written < target_bytes {
        file.write_all(&chunk)?;
        written += SEQ_CHUNK_BYTES as u64;
    }
    file.sync_all()?;
    let secs = started.elapsed().as_secs_f64();

    Ok((written as f64 / (1024.0 * 1024.0)) / secs)
}

/// Filesystem type of the mount that contains `path`, by longest-prefix match over `/proc/mounts`.
fn filesystem_for(path: &Path) -> Option<String> {
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mounts = fs::read_to_string("/proc/mounts").ok()?;
    filesystem_for_in_mounts(&target, &mounts)
}

fn filesystem_for_in_mounts(target: &Path, mounts: &str) -> Option<String> {
    let mut best: Option<(usize, String)> = None;
    for line in mounts.lines() {
        let mut fields = line.split_whitespace();
        let (Some(_device), Some(mount_point), Some(fs_type)) = (fields.next(), fields.next(), fields.next()) else {
            continue;
        };
        let mount_path = PathBuf::from(unescape_mount_path(mount_point));
        if target.starts_with(&mount_path) {
            let depth = mount_path.components().count();
            if best.as_ref().is_none_or(|(best_depth, _)| depth >= *best_depth) {
                best = Some((depth, fs_type.to_string()));
            }
        }
    }
    best.map(|(_, fs_type)| fs_type)
}

fn unescape_mount_path(raw: &str) -> String {
    raw.replace("\\040", " ")
        .replace("\\011", "\t")
        .replace("\\012", "\n")
        .replace("\\134", "\\")
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::{Path, PathBuf},
        sync::atomic::{AtomicU64, Ordering},
    };

    use super::{Sample, filesystem_for_in_mounts, measure_with, scratch_path};

    fn unique_test_dir(tag: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("tari-vn-bench-{tag}-{}-{seq}", std::process::id()))
    }

    #[test]
    fn filesystem_for_in_mounts_handles_rootfs_overmounts_and_escaped_spaces() {
        let mounts = "\
rootfs / rootfs rw 0 0
/dev/sda1 / ext4 rw,relatime 0 0

/dev/sdb1 /var/lib/tari xfs rw,relatime 0 0
tmpfs /var/lib/tari tmpfs rw,nosuid 0 0
/dev/sdc1 /mnt/tari\\040data ext4 rw,relatime 0 0
";
        assert_eq!(
            filesystem_for_in_mounts(Path::new("/var/log"), mounts).as_deref(),
            Some("ext4")
        );
        assert_eq!(
            filesystem_for_in_mounts(Path::new("/var/lib/tari/db"), mounts).as_deref(),
            Some("tmpfs")
        );
        assert_eq!(
            filesystem_for_in_mounts(Path::new("/mnt/tari data/vn"), mounts).as_deref(),
            Some("ext4")
        );
    }

    #[test]
    fn filesystem_for_in_mounts_reports_rootfs_when_it_is_the_only_root() {
        let mounts = "rootfs / rootfs rw 0 0\n";
        assert_eq!(
            filesystem_for_in_mounts(Path::new("/var/lib/tari"), mounts).as_deref(),
            Some("rootfs")
        );
    }

    #[test]
    fn measure_with_removes_scratch_file_when_sequential_write_fails() {
        let dir = unique_test_dir("seq-fail");
        let err = measure_with(
            &dir,
            1024,
            |scratch| {
                fs::write(scratch, b"fsync data")?;
                Ok(Sample::from_millis(vec![1.0]))
            },
            |scratch| {
                fs::write(scratch, vec![0x5Au8; 4096])?;
                anyhow::bail!("simulated ENOSPC")
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("measuring sequential write throughput"), "{err:#}");
        assert!(!scratch_path(&dir).exists(), "scratch file must be removed on error");
        let _ignore = fs::remove_dir_all(&dir);
    }

    #[test]
    fn measure_with_removes_scratch_file_when_fsync_fails() {
        let dir = unique_test_dir("fsync-fail");
        let err = measure_with(
            &dir,
            1024,
            |scratch| {
                fs::write(scratch, b"partial")?;
                anyhow::bail!("simulated fsync error")
            },
            |_| unreachable!("sequential write must not run after fsync failure"),
        )
        .unwrap_err();
        assert!(err.to_string().contains("measuring fsync latency"), "{err:#}");
        assert!(!scratch_path(&dir).exists(), "scratch file must be removed on error");
        let _ignore = fs::remove_dir_all(&dir);
    }
}
