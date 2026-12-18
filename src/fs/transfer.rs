use anyhow::{Result, bail};
use crossbeam_channel::{Receiver, Sender, unbounded};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferOp {
    Copy,
    Move,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictAction {
    Overwrite,
    KeepBoth,
    Skip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConflictResolution {
    pub action: ConflictAction,
    pub apply_to_all: bool,
}

#[derive(Debug, Clone)]
pub struct ConflictPrompt {
    pub destination: PathBuf,
    pub responder: Sender<ConflictResolution>,
}

#[derive(Debug, Clone)]
pub struct TransferProgress {
    pub job_id: u64,
    pub op: TransferOp,
    pub current_item: String,
    pub done_items: usize,
    pub total_items: usize,
    pub completed_bytes: u64,
    pub total_bytes: u64,
}

#[derive(Debug, Clone)]
pub enum TransferEvent {
    Progress(TransferProgress),
    Conflict(ConflictPrompt),
    Finished {
        job_id: u64,
        op: TransferOp,
        affected_dirs: Vec<PathBuf>,
        canceled: bool,
        error: Option<String>,
    },
}

pub struct TransferEngine {
    event_tx: Sender<TransferEvent>,
    event_rx: Receiver<TransferEvent>,
    next_job_id: AtomicU64,
    cancel_flags: parking_lot::Mutex<std::collections::HashMap<u64, Arc<AtomicBool>>>,
}

impl TransferEngine {
    pub fn new() -> Arc<Self> {
        let (event_tx, event_rx) = unbounded();
        Arc::new(Self {
            event_tx,
            event_rx,
            next_job_id: AtomicU64::new(1),
            cancel_flags: parking_lot::Mutex::new(std::collections::HashMap::new()),
        })
    }

    pub fn receiver(&self) -> Receiver<TransferEvent> {
        self.event_rx.clone()
    }

    pub fn cancel_job(&self, job_id: u64) {
        if let Some(flag) = self.cancel_flags.lock().get(&job_id) {
            flag.store(true, Ordering::Relaxed);
        }
    }

    pub fn submit(
        self: &Arc<Self>,
        op: TransferOp,
        sources: Vec<PathBuf>,
        dest_dir: PathBuf,
    ) -> u64 {
        let job_id = self.next_job_id.fetch_add(1, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel_flags.lock().insert(job_id, Arc::clone(&cancel));

        let this = Arc::clone(self);
        std::thread::Builder::new()
            .name(format!("reveal-transfer-{job_id}"))
            .spawn(move || {
                let res = execute_transfer(
                    job_id,
                    op,
                    &sources,
                    &dest_dir,
                    &cancel,
                    &this.event_tx,
                );
                this.cancel_flags.lock().remove(&job_id);

                let mut affected_dirs = vec![dest_dir.clone()];
                for s in &sources {
                    if let Some(p) = s.parent() {
                        let p = p.to_path_buf();
                        if !affected_dirs.contains(&p) {
                            affected_dirs.push(p);
                        }
                    }
                }

                let (canceled, error) = match res {
                    Ok(was_canceled) => (was_canceled, None),
                    Err(e) => (cancel.load(Ordering::Relaxed), Some(e.to_string())),
                };

                let _ = this.event_tx.send(TransferEvent::Finished {
                    job_id,
                    op,
                    affected_dirs,
                    canceled,
                    error,
                });
            })
            .ok();

        job_id
    }
}

fn execute_transfer(
    job_id: u64,
    op: TransferOp,
    sources: &[PathBuf],
    dest_dir: &Path,
    cancel: &AtomicBool,
    event_tx: &Sender<TransferEvent>,
) -> Result<bool> {
    if !dest_dir.is_dir() {
        bail!("目标路径不是有效文件夹: {}", dest_dir.display());
    }

    let total_bytes: u64 = sources.iter().map(|s| compute_size(s)).sum();
    let total_items = sources.len();
    let mut completed_bytes = 0u64;
    let mut remembered_action: Option<ConflictAction> = None;

    for (idx, src) in sources.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Ok(true);
        }
        let Some(name) = src.file_name() else {
            continue;
        };
        let mut target = dest_dir.join(name);

        // 防止将文件夹复制/移动到自身或子目录内导致死循环
        if src.is_dir() && (dest_dir == src || dest_dir.starts_with(src)) {
            bail!("无法将文件夹「{}」放入自身或其子目录中", name.to_string_lossy());
        }

        // 同目录复制直接生成“副本”而不弹冲突；同目录移动则跳过
        if target == *src {
            match op {
                TransferOp::Copy => target = unique_copy_path(&target),
                TransferOp::Move => continue,
            }
        } else if target.exists() {
            let action = match remembered_action {
                Some(a) => a,
                None => {
                    let (tx, rx) = unbounded();
                    let _ = event_tx.send(TransferEvent::Conflict(ConflictPrompt {
                        destination: target.clone(),
                        responder: tx,
                    }));
                    let resolution = rx.recv().unwrap_or(ConflictResolution {
                        action: ConflictAction::Skip,
                        apply_to_all: false,
                    });
                    if resolution.apply_to_all {
                        remembered_action = Some(resolution.action);
                    }
                    resolution.action
                }
            };

            match action {
                ConflictAction::Skip => continue,
                ConflictAction::KeepBoth => target = unique_copy_path(&target),
                ConflictAction::Overwrite => {
                    if target.is_dir() {
                        std::fs::remove_dir_all(&target)?;
                    } else {
                        std::fs::remove_file(&target)?;
                    }
                }
            }
        }

        let item_name = name.to_string_lossy().into_owned();
        let _ = event_tx.send(TransferEvent::Progress(TransferProgress {
            job_id,
            op,
            current_item: item_name.clone(),
            done_items: idx,
            total_items,
            completed_bytes,
            total_bytes,
        }));

        match op {
            TransferOp::Move => {
                // 同卷 O(1) 原子 rename；跨卷失败时退化为复制后删除源
                if std::fs::rename(src, &target).is_ok() {
                    completed_bytes = completed_bytes.saturating_add(compute_size(&target));
                } else {
                    copy_recursive(
                        src,
                        &target,
                        cancel,
                        &mut completed_bytes,
                        total_bytes,
                        job_id,
                        op,
                        &item_name,
                        idx,
                        total_items,
                        event_tx,
                    )?;
                    if cancel.load(Ordering::Relaxed) {
                        return Ok(true);
                    }
                    if src.is_dir() {
                        std::fs::remove_dir_all(src)?;
                    } else {
                        std::fs::remove_file(src)?;
                    }
                }
            }
            TransferOp::Copy => {
                copy_recursive(
                    src,
                    &target,
                    cancel,
                    &mut completed_bytes,
                    total_bytes,
                    job_id,
                    op,
                    &item_name,
                    idx,
                    total_items,
                    event_tx,
                )?;
            }
        }
    }

    Ok(cancel.load(Ordering::Relaxed))
}

#[allow(clippy::too_many_arguments)]
fn copy_recursive(
    src: &Path,
    dst: &Path,
    cancel: &AtomicBool,
    completed_bytes: &mut u64,
    total_bytes: u64,
    job_id: u64,
    op: TransferOp,
    current_item: &str,
    done_items: usize,
    total_items: usize,
    event_tx: &Sender<TransferEvent>,
) -> Result<()> {
    if cancel.load(Ordering::Relaxed) {
        return Ok(());
    }
    let meta = std::fs::symlink_metadata(src)?;
    if meta.file_type().is_symlink() {
        let link_target = std::fs::read_link(src)?;
        std::os::unix::fs::symlink(link_target, dst)?;
        return Ok(());
    }
    if meta.is_dir() {
        std::fs::create_dir_all(dst)?;
        for entry in std::fs::read_dir(src)? {
            let entry = entry?;
            copy_recursive(
                &entry.path(),
                &dst.join(entry.file_name()),
                cancel,
                completed_bytes,
                total_bytes,
                job_id,
                op,
                current_item,
                done_items,
                total_items,
                event_tx,
            )?;
            if cancel.load(Ordering::Relaxed) {
                return Ok(());
            }
        }
        return Ok(());
    }

    let mut reader = std::fs::File::open(src)?;
    let mut writer = std::fs::File::create(dst)?;
    let mut buf = vec![0u8; 256 * 1024];
    let mut last_sent = *completed_bytes;

    loop {
        if cancel.load(Ordering::Relaxed) {
            drop(writer);
            let _ = std::fs::remove_file(dst);
            return Ok(());
        }
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        writer.write_all(&buf[..n])?;
        *completed_bytes = completed_bytes.saturating_add(n as u64);
        if completed_bytes.saturating_sub(last_sent) >= 512 * 1024 {
            last_sent = *completed_bytes;
            let _ = event_tx.send(TransferEvent::Progress(TransferProgress {
                job_id,
                op,
                current_item: current_item.to_string(),
                done_items,
                total_items,
                completed_bytes: *completed_bytes,
                total_bytes,
            }));
        }
    }
    let _ = std::fs::set_permissions(dst, meta.permissions());
    Ok(())
}

fn compute_size(path: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if !meta.is_dir() {
        return meta.len();
    }
    let mut total = 0u64;
    if let Ok(rd) = std::fs::read_dir(path) {
        for e in rd.flatten() {
            total = total.saturating_add(compute_size(&e.path()));
        }
    }
    total
}

pub fn unique_copy_path(dest: &Path) -> PathBuf {
    let parent = dest.parent().unwrap_or_else(|| Path::new(""));
    let stem = dest
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    let ext = dest
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();

    let first = parent.join(format!("{stem} 副本{ext}"));
    if !first.exists() {
        return first;
    }
    for i in 2..10_000 {
        let candidate = parent.join(format!("{stem} 副本 {i}{ext}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    parent.join(format!("{stem}-{}{ext}", std::process::id()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn copy_move_and_conflict_resolution() {
        let dir = tempdir().unwrap();
        let src_dir = dir.path().join("src");
        let dst_dir = dir.path().join("dst");
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::create_dir_all(&dst_dir).unwrap();

        let file = src_dir.join("hello.txt");
        std::fs::write(&file, "v1").unwrap();
        std::fs::write(dst_dir.join("hello.txt"), "existing").unwrap();

        let engine = TransferEngine::new();
        let rx = engine.receiver();
        let _job_id = engine.submit(TransferOp::Copy, vec![file.clone()], dst_dir.clone());

        loop {
            match rx.recv().unwrap() {
                TransferEvent::Conflict(prompt) => {
                    prompt
                        .responder
                        .send(ConflictResolution {
                            action: ConflictAction::KeepBoth,
                            apply_to_all: false,
                        })
                        .unwrap();
                }
                TransferEvent::Finished { error, canceled, .. } => {
                    assert!(error.is_none());
                    assert!(!canceled);
                    break;
                }
                TransferEvent::Progress(_) => {}
            }
        }

        assert_eq!(std::fs::read_to_string(dst_dir.join("hello.txt")).unwrap(), "existing");
        assert_eq!(std::fs::read_to_string(dst_dir.join("hello 副本.txt")).unwrap(), "v1");

        // 测试移动 + Overwrite + apply_to_all
        let f1 = src_dir.join("a.txt");
        let f2 = src_dir.join("b.txt");
        std::fs::write(&f1, "new-a").unwrap();
        std::fs::write(&f2, "new-b").unwrap();
        std::fs::write(dst_dir.join("a.txt"), "old-a").unwrap();
        std::fs::write(dst_dir.join("b.txt"), "old-b").unwrap();

        let _ = engine.submit(TransferOp::Move, vec![f1.clone(), f2.clone()], dst_dir.clone());
        let mut prompts = 0;
        loop {
            match rx.recv().unwrap() {
                TransferEvent::Conflict(prompt) => {
                    prompts += 1;
                    prompt
                        .responder
                        .send(ConflictResolution {
                            action: ConflictAction::Overwrite,
                            apply_to_all: true,
                        })
                        .unwrap();
                }
                TransferEvent::Finished { error, canceled, .. } => {
                    assert!(error.is_none());
                    assert!(!canceled);
                    break;
                }
                TransferEvent::Progress(_) => {}
            }
        }
        assert_eq!(prompts, 1, "apply_to_all 后不应重复弹窗");
        assert!(!f1.exists() && !f2.exists());
        assert_eq!(std::fs::read_to_string(dst_dir.join("a.txt")).unwrap(), "new-a");
        assert_eq!(std::fs::read_to_string(dst_dir.join("b.txt")).unwrap(), "new-b");

        // 防止文件夹复制到自身子目录
        let nested = src_dir.join("nested");
        std::fs::create_dir_all(&nested).unwrap();
        let _ = engine.submit(TransferOp::Copy, vec![src_dir.clone()], nested);
        loop {
            if let TransferEvent::Finished { error, .. } = rx.recv().unwrap() {
                assert!(error.is_some());
                break;
            }
        }
    }
}
