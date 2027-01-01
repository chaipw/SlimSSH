use russh_sftp::client::SftpSession;
use tokio::io::AsyncReadExt;

fn parent_pid(status: &str) -> Result<u32, String> {
    status.lines().find_map(|line| line.strip_prefix("PPid:"))
        .and_then(|value| value.trim().parse::<u32>().ok()).filter(|pid| *pid > 0)
        .ok_or_else(|| "远端未提供进程信息".into())
}

fn uid_of(status: &str) -> Option<u32> {
    status.lines().find_map(|line| line.strip_prefix("Uid:"))
        .and_then(|value| value.split_whitespace().next())
        .and_then(|value| value.parse::<u32>().ok())
}

fn child_pids(children: &str) -> Vec<u32> {
    children.split_whitespace().filter_map(|value| value.parse::<u32>().ok())
        .filter(|pid| *pid > 0).take(64).collect()
}

/// Parses /proc/<pid>/stat into (comm, ppid, pgrp, tty_nr, tpgid).
fn stat_fields(stat: &str) -> Option<(String, u32, u32, i64, i64)> {
    let open = stat.find('(')?;
    let close = stat.rfind(')')?;
    if close <= open {
        return None;
    }
    let comm = stat[open + 1..close].to_string();
    let mut fields = stat[close + 1..].split_whitespace();
    let _state = fields.next()?;
    let ppid = fields.next()?.parse::<u32>().ok()?;
    let pgrp = fields.next()?.parse::<u32>().ok()?;
    let _session = fields.next()?;
    let tty_nr = fields.next()?.parse::<i64>().ok()?;
    let tpgid = fields.next()?.parse::<i64>().ok()?;
    Some((comm, ppid, pgrp, tty_nr, tpgid))
}

fn is_shell_name(comm: &str) -> bool {
    matches!(comm, "bash" | "sh" | "zsh" | "dash" | "ksh" | "mksh" | "fish" | "tcsh" | "csh" | "ash" | "busybox")
}

/// Shells plus wrappers that switch the interactive shell (`su - poc`, `sudo -i`, ...).
fn is_shell_process(comm: &str) -> bool {
    is_shell_name(comm) || matches!(comm, "su" | "sudo" | "doas" | "login" | "newgrp")
}

pub(super) async fn read_proc(sftp: &SftpSession, path: String) -> Result<String, String> {
    let file = sftp.open(path).await.map_err(|error| error.to_string())?;
    let mut text = String::new();
    file.take(8192).read_to_string(&mut text).await.map_err(|error| error.to_string())?;
    Ok(text)
}

async fn pick_shell(sftp: &SftpSession, candidates: &[u32], own: u32) -> Option<u32> {
    for &pid in candidates {
        if pid == own { continue; }
        if let Ok(input) = sftp.read_link(format!("/proc/{pid}/fd/0")).await {
            if input.starts_with("/dev/pts/") || input.starts_with("/dev/tty") {
                return Some(pid);
            }
        }
    }
    for &pid in candidates {
        if pid == own { continue; }
        if let Ok(stat) = read_proc(sftp, format!("/proc/{pid}/stat")).await {
            if let Some((_, _, _, tty_nr, _)) = stat_fields(&stat) {
                if tty_nr != 0 {
                    return Some(pid);
                }
            }
        }
    }
    None
}

/// Descends from the original PTY login shell to the currently active shell on
/// the same terminal, following `su - user`, `sudo -i`, nested shells, etc.
pub(super) async fn active_shell(sftp: &SftpSession, root: u32) -> u32 {
    let mut current = root;
    let mut tty = read_proc(sftp, format!("/proc/{root}/stat")).await.ok()
        .and_then(|stat| stat_fields(&stat))
        .map(|(_, _, _, tty, _)| tty)
        .unwrap_or(0);
    for _ in 0..8 {
        let Ok(children_text) = read_proc(sftp, format!("/proc/{current}/task/{current}/children")).await else {
            break;
        };
        let mut candidates = Vec::new();
        let mut foreground: Option<u32> = None;
        for pid in child_pids(&children_text) {
            let Ok(stat) = read_proc(sftp, format!("/proc/{pid}/stat")).await else { continue };
            let Some((comm, ppid, pgrp, child_tty, tpgid)) = stat_fields(&stat) else { continue };
            if ppid != current || !is_shell_process(&comm) {
                continue;
            }
            if tty == 0 {
                tty = child_tty;
            } else if child_tty != tty {
                continue;
            }
            candidates.push(pid);
            if tpgid > 0 && (pid as i64 == tpgid || pgrp as i64 == tpgid) {
                foreground = Some(pid);
            }
        }
        let Some(next) = foreground.or_else(|| candidates.first().copied()) else {
            break;
        };
        current = next;
    }
    current
}

/// The SFTP process and PTY login shell are siblings under the same sshd
/// connection. Follow only that connection, without shell commands or rc edits.
pub(super) async fn find_shell(sftp: &SftpSession) -> Result<u32, String> {
    let own = sftp.read_link("/proc/self").await.map_err(|error| error.to_string())?;
    let own: u32 = own.trim().parse().map_err(|_| "远端未提供 Linux procfs".to_string())?;
    let status = read_proc(sftp, format!("/proc/{own}/status")).await?;
    let parent = parent_pid(&status)?;

    let mut candidates = Vec::new();
    if let Ok(children) = read_proc(sftp, format!("/proc/{parent}/task/{parent}/children")).await {
        candidates = child_pids(&children);
    }
    if let Some(pid) = pick_shell(sftp, &candidates, own).await {
        return Ok(pid);
    }

    // Fallback when /proc/<pid>/task/<tid>/children is unavailable: scan /proc for
    // children of the sshd session process or same-user shells attached to a TTY.
    let uid = uid_of(&status);
    if let Ok(entries) = sftp.read_dir("/proc").await {
        let mut scanned = 0usize;
        let mut fallback = Vec::new();
        for entry in entries {
            let Ok(pid) = entry.file_name().parse::<u32>() else { continue };
            if pid <= 1 || pid == own { continue; }
            scanned += 1;
            if scanned > 2048 { break; }
            let Ok(stat) = read_proc(sftp, format!("/proc/{pid}/stat")).await else { continue };
            let Some((comm, ppid, _, tty_nr, _)) = stat_fields(&stat) else { continue };
            if ppid == parent {
                fallback.push(pid);
            } else if tty_nr != 0 && uid.is_some() && is_shell_process(&comm) {
                if let Ok(pid_status) = read_proc(sftp, format!("/proc/{pid}/status")).await {
                    if uid_of(&pid_status) == uid {
                        fallback.push(pid);
                    }
                }
            }
        }
        if let Some(pid) = pick_shell(sftp, &fallback, own).await {
            return Ok(pid);
        }
    }
    Err("当前 SSH 会话未提供可跟随的登录终端".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_only_the_parent_field_and_rejects_invalid_pids() {
        assert_eq!(parent_pid("Name:\tsftp\nPid:\t123\nPPid:\t42\n").unwrap(), 42);
        assert!(parent_pid("Pid: 12\nPPid: 0\n").is_err());
        assert!(parent_pid("PPid: ../../other").is_err());
    }
    #[test]
    fn bounds_process_candidates_and_accepts_only_numeric_pids() {
        assert_eq!(child_pids("12 34\n0 nope ../../99"), vec![12, 34]);
        assert_eq!(child_pids(&"123 ".repeat(1000)).len(), 64);
    }
    #[test]
    fn parses_proc_stat_fields_with_spaces_in_comm() {
        let (comm, ppid, pgrp, tty, tpgid) = stat_fields("123 (bash) S 42 123 123 34816 123 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0").unwrap();
        assert_eq!(comm, "bash");
        assert_eq!(ppid, 42);
        assert_eq!(pgrp, 123);
        assert_eq!(tty, 34816);
        assert_eq!(tpgid, 123);
        assert!(stat_fields("broken stat").is_none());
        assert_eq!(uid_of("Name:\tsftp\nUid:\t1000\t1000\t1000\t1000\n"), Some(1000));
        assert!(is_shell_name("bash"));
        assert!(!is_shell_name("sftp-server"));
        assert!(is_shell_process("su"));
        assert!(is_shell_process("bash"));
        assert!(!is_shell_process("sftp-server"));
    }
}
