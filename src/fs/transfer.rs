use anyhow::{Result, bail};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, unbounded};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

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
    pub job_id: u64,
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
    subscribers: Mutex<HashMap<u64, Sender<TransferEvent>>>,
    next_job_id: AtomicU64,
    cancel_flags: Mutex<HashMap<u64, Arc<AtomicBool>>>,
}

impl TransferEngine {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            subscribers: Mutex::new(HashMap::new()),
            next_job_id: AtomicU64::new(1),
            cancel_flags: Mutex::new(HashMap::new()),
        })
    }

    pub fn subscribe(&self, window_id: u64) -> Receiver<TransferEvent> {
        let (tx, rx) = unbounded();
        self.subscribers.lock().insert(window_id, tx);
        rx
    }

    pub fn unsubscribe(&self, window_id: u64) {
        self.subscribers.lock().remove(&window_id);
    }

    fn send_to_owner(&self, owner_window_id: u64, event: TransferEvent) {
        let mut subs = self.subscribers.lock();
        if let Some(tx) = subs.get(&owner_window_id)
            && tx.send(event).is_err()
        {
            subs.remove(&owner_window_id);
        }
    }

    fn broadcast(&self, event: TransferEvent) {
        let mut subs = self.subscribers.lock();
        subs.retain(|_, tx| tx.send(event.clone()).is_ok());
    }

    pub fn cancel_job(&self, job_id: u64) {
        if let Some(flag) = self.cancel_flags.lock().get(&job_id) {
            flag.store(true, Ordering::Relaxed);
        }
    }

    pub fn submit(
        self: &Arc<Self>,
        owner_window_id: u64,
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
                    &this,
                    owner_window_id,
                    job_id,
                    op,
                    &sources,
                    &dest_dir,
                    &cancel,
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

                // 完成事件广播给所有窗口，确保多窗口都刷新受影响目录
                this.broadcast(TransferEvent::Finished {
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

fn is_same_entity(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (std::fs::symlink_metadata(a), std::fs::symlink_metadata(b)) {
        (Ok(ma), Ok(mb)) => ma.dev() == mb.dev() && ma.ino() == mb.ino(),
        _ => false,
    }
}

fn is_self_or_descendant(src: &Path, dest_dir: &Path) -> bool {
    let src_canon = std::fs::canonicalize(src).unwrap_or_else(|_| src.to_path_buf());
    let dst_canon = std::fs::canonicalize(dest_dir).unwrap_or_else(|_| dest_dir.to_path_buf());
    dst_canon == src_canon || dst_canon.starts_with(&src_canon)
}

fn backup_path_for(target: &Path, job_id: u64) -> PathBuf {
    let parent = target.parent().unwrap_or_else(|| Path::new(""));
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "item".into());
    for attempt in 0..1000u32 {
        let candidate = parent.join(format!(".reveal-backup-{job_id}-{attempt}-{name}"));
        if std::fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
    }
    parent.join(format!(".reveal-backup-{job_id}-{name}"))
}

fn execute_transfer(
    engine: &TransferEngine,
    owner_window_id: u64,
    job_id: u64,
    op: TransferOp,
    sources: &[PathBuf],
    dest_dir: &Path,
    cancel: &AtomicBool,
) -> Result<bool> {
    if !dest_dir.is_dir() {
        bail!("目标路径不是有效文件夹: {}", dest_dir.display());
    }

    // 仅在 Copy 时预先统计总字节；Move 默认走 O(1) 原子 rename，避免对大目录做无意义的递归 stat
    let mut total_bytes: u64 = match op {
        TransferOp::Copy => sources.iter().map(|s| compute_size(s)).sum(),
        TransferOp::Move => 0,
    };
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

        // 仅对真实目录（非软链接）用 canonicalize 防止放入自身或子目录内
        let src_is_real_dir = std::fs::symlink_metadata(src)
            .map(|m| m.file_type().is_dir())
            .unwrap_or(false);
        if src_is_real_dir && is_self_or_descendant(src, dest_dir) {
            bail!(
                "无法将文件夹「{}」放入自身或其子目录中",
                name.to_string_lossy()
            );
        }

        let mut overwrite_backup: Option<PathBuf> = None;

        // 通过 (dev, ino) 判断是否指向同一物理实体（覆盖 /tmp 与 /private/tmp 等软链接场景）
        if is_same_entity(src, &target) {
            match op {
                TransferOp::Copy => target = unique_copy_path(&target),
                TransferOp::Move => continue,
            }
        } else if std::fs::symlink_metadata(&target).is_ok() {
            let action = match remembered_action {
                Some(a) => a,
                None => {
                    let (tx, rx) = unbounded();
                    engine.send_to_owner(
                        owner_window_id,
                        TransferEvent::Conflict(ConflictPrompt {
                            job_id,
                            destination: target.clone(),
                            responder: tx,
                        }),
                    );
                    let resolution = loop {
                        if cancel.load(Ordering::Relaxed) {
                            return Ok(true);
                        }
                        match rx.recv_timeout(Duration::from_millis(80)) {
                            Ok(r) => break r,
                            Err(RecvTimeoutError::Timeout) => continue,
                            Err(RecvTimeoutError::Disconnected) => {
                                break ConflictResolution {
                                    action: ConflictAction::Skip,
                                    apply_to_all: false,
                                };
                            }
                        }
                    };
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
                    // 安全覆盖：先备份原目标到同目录隐藏路径，待新写入成功后再删除备份；失败/取消自动回滚
                    let backup = backup_path_for(&target, job_id);
                    std::fs::rename(&target, &backup)?;
                    overwrite_backup = Some(backup);
                }
            }
        }

        let item_name = name.to_string_lossy().into_owned();
        engine.send_to_owner(
            owner_window_id,
            TransferEvent::Progress(TransferProgress {
                job_id,
                op,
                current_item: item_name.clone(),
                done_items: idx,
                total_items,
                completed_bytes,
                total_bytes,
            }),
        );

        // 区分「已完成提交（不可回滚）」与「未提交/中断（应回滚备份）」，避免移动已原子提交后被迟到的取消信号误删唯一源文件
        let mut committed = false;
        let transfer_res: Result<()> = match op {
            TransferOp::Move => match std::fs::rename(src, &target) {
                Ok(()) => {
                    committed = true;
                    Ok(())
                }
                Err(err) if err.kind() == std::io::ErrorKind::CrossesDevices => {
                    // 仅在真正跨卷（EXDEV）时回退复制+删除，权限错误等直接上抛避免留下孤立副本
                    total_bytes = total_bytes.saturating_add(compute_size(src));
                    copy_recursive(
                        engine,
                        owner_window_id,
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
                    )
                    .and_then(|()| {
                        if cancel.load(Ordering::Relaxed) {
                            return Ok(());
                        }
                        // 先删除备份确认目标落定，再删源文件，避免源已删后被回滚误删目标
                        if let Some(backup) = overwrite_backup.take() {
                            let _ = remove_path_any(&backup);
                        }
                        committed = true;
                        remove_path_any(src)?;
                        Ok(())
                    })
                }
                Err(err) => Err(err.into()),
            },
            TransferOp::Copy => copy_recursive(
                engine,
                owner_window_id,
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
            )
            .map(|()| {
                if !cancel.load(Ordering::Relaxed) {
                    committed = true;
                }
            }),
        };

        if committed {
            if let Some(backup) = overwrite_backup {
                let _ = remove_path_any(&backup);
            }
            transfer_res?;
        } else {
            if let Some(backup) = overwrite_backup {
                // 仅对尚未提交的半成品清理并恢复原有目标文件
                let _ = remove_path_any(&target);
                let _ = std::fs::rename(&backup, &target);
            }
            transfer_res?;
            return Ok(true);
        }
    }

    Ok(cancel.load(Ordering::Relaxed))
}

fn remove_path_any(path: &Path) -> std::io::Result<()> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.file_type().is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    }
}

#[allow(clippy::too_many_arguments)]
fn copy_recursive(
    engine: &TransferEngine,
    owner_window_id: u64,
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
                engine,
                owner_window_id,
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
            engine.send_to_owner(
                owner_window_id,
                TransferEvent::Progress(TransferProgress {
                    job_id,
                    op,
                    current_item: current_item.to_string(),
                    done_items,
                    total_items,
                    completed_bytes: *completed_bytes,
                    total_bytes,
                }),
            );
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
    if std::fs::symlink_metadata(&first).is_err() {
        return first;
    }
    for i in 2..10_000 {
        let candidate = parent.join(format!("{stem} 副本 {i}{ext}"));
        if std::fs::symlink_metadata(&candidate).is_err() {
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
        let rx = engine.subscribe(1);
        let _job_id = engine.submit(1, TransferOp::Copy, vec![file.clone()], dst_dir.clone());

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
                TransferEvent::Finished {
                    error, canceled, ..
                } => {
                    assert!(error.is_none());
                    assert!(!canceled);
                    break;
                }
                TransferEvent::Progress(_) => {}
            }
        }

        assert_eq!(
            std::fs::read_to_string(dst_dir.join("hello.txt")).unwrap(),
            "existing"
        );
        assert_eq!(
            std::fs::read_to_string(dst_dir.join("hello 副本.txt")).unwrap(),
            "v1"
        );

        // 测试移动 + Overwrite + apply_to_all
        let f1 = src_dir.join("a.txt");
        let f2 = src_dir.join("b.txt");
        std::fs::write(&f1, "new-a").unwrap();
        std::fs::write(&f2, "new-b").unwrap();
        std::fs::write(dst_dir.join("a.txt"), "old-a").unwrap();
        std::fs::write(dst_dir.join("b.txt"), "old-b").unwrap();

        let _ = engine.submit(
            1,
            TransferOp::Move,
            vec![f1.clone(), f2.clone()],
            dst_dir.clone(),
        );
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
                TransferEvent::Finished {
                    error, canceled, ..
                } => {
                    assert!(error.is_none());
                    assert!(!canceled);
                    break;
                }
                TransferEvent::Progress(_) => {}
            }
        }
        assert_eq!(prompts, 1, "apply_to_all 后不应重复弹窗");
        assert!(!f1.exists() && !f2.exists());
        assert_eq!(
            std::fs::read_to_string(dst_dir.join("a.txt")).unwrap(),
            "new-a"
        );
        assert_eq!(
            std::fs::read_to_string(dst_dir.join("b.txt")).unwrap(),
            "new-b"
        );

        // 防止文件夹复制到自身子目录
        let nested = src_dir.join("nested");
        std::fs::create_dir_all(&nested).unwrap();
        let _ = engine.submit(1, TransferOp::Copy, vec![src_dir.clone()], nested);
        loop {
            if let TransferEvent::Finished { error, .. } = rx.recv().unwrap() {
                assert!(error.is_some());
                break;
            }
        }
    }

    #[test]
    fn same_inode_symlink_copy_never_deletes_source_and_overwrite_rolls_back() {
        let dir = tempdir().unwrap();
        let real_dir = dir.path().join("real");
        std::fs::create_dir_all(&real_dir).unwrap();
        let link_dir = dir.path().join("alias");
        std::os::unix::fs::symlink(&real_dir, &link_dir).unwrap();

        let orig = real_dir.join("important.txt");
        std::fs::write(&orig, "precious").unwrap();

        let engine = TransferEngine::new();
        let rx = engine.subscribe(1);

        // 通过软链接别名路径向同一物理目录复制：绝不可覆盖删除原文件，应生成副本
        let _ = engine.submit(
            1,
            TransferOp::Copy,
            vec![link_dir.join("important.txt")],
            real_dir.clone(),
        );
        loop {
            if let TransferEvent::Finished { error, .. } = rx.recv().unwrap() {
                assert!(error.is_none());
                break;
            }
        }
        assert_eq!(std::fs::read_to_string(&orig).unwrap(), "precious");
        assert_eq!(
            std::fs::read_to_string(real_dir.join("important 副本.txt")).unwrap(),
            "precious"
        );

        // 覆盖过程中若源不存在导致失败，目标原文件应自动回滚保留
        let missing_src = dir.path().join("important.txt");
        std::fs::write(&missing_src, "temp").unwrap();
        let dst_target = real_dir.join("important.txt");
        let _ = engine.submit(
            1,
            TransferOp::Copy,
            vec![missing_src.clone()],
            real_dir.clone(),
        );
        loop {
            match rx.recv().unwrap() {
                TransferEvent::Conflict(prompt) => {
                    // 在响应覆盖前删掉源文件以模拟拷贝失败
                    std::fs::remove_file(&missing_src).unwrap();
                    prompt
                        .responder
                        .send(ConflictResolution {
                            action: ConflictAction::Overwrite,
                            apply_to_all: false,
                        })
                        .unwrap();
                }
                TransferEvent::Finished { error, .. } => {
                    assert!(error.is_some());
                    break;
                }
                TransferEvent::Progress(_) => {}
            }
        }
        assert_eq!(
            std::fs::read_to_string(&dst_target).unwrap(),
            "precious",
            "覆盖失败后原有目标文件必须被完整回滚保留"
        );
    }
}
