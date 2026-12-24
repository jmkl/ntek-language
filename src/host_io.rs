//! Opt-in IO host functions for embedders (spec §11.5).
//!
//! The interpreter core is pure computation; everything effectful is a
//! host function. [`register_io_fns`] registers the filesystem / environment
//! / stdio / process functions an embedder chooses to expose — the `ntek`
//! CLI enables all of them, sandboxed hosts set `fs_root` and leave
//! `allow_exec`/`allow_exit` off. Fallible functions return
//! `result<_, str>`, so scripts handle failures with `?`.

use std::io::{BufRead, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use crate::engine::Engine;
use crate::error::Error;
use crate::types::Type;
use crate::value::Value;

/// Options for [`register_io_fns`].
#[derive(Debug, Clone, Default)]
pub struct IoOptions {
    /// When set, every filesystem path is resolved inside this directory
    /// (lexically normalized; escapes are errors). `None` = as given.
    pub fs_root: Option<PathBuf>,
    /// Script arguments returned by `args()`.
    pub args: Vec<String>,
    /// Register `exit` (terminates the host process! Off by default).
    pub allow_exit: bool,
    /// Register `exec` (runs arbitrary programs. Off by default).
    pub allow_exec: bool,
}

struct IoState {
    root: Option<PathBuf>,
}

impl IoState {
    fn new(root: Option<PathBuf>) -> Self {
        Self {
            root: root.map(|r| normalize_lexical(&r)),
        }
    }

    fn resolve(&self, path: &str) -> Result<PathBuf, String> {
        let p = Path::new(path);
        match &self.root {
            None => Ok(p.to_path_buf()),
            Some(root) => {
                let candidate = if p.is_absolute() {
                    normalize_lexical(p)
                } else {
                    normalize_lexical(&root.join(p))
                };
                if candidate.starts_with(root) {
                    Ok(candidate)
                } else {
                    Err(format!("path `{path}` escapes the IO root"))
                }
            }
        }
    }
}

fn normalize_lexical(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in p.components() {
        match comp {
            Component::Prefix(prefix) => out.push(prefix.as_os_str()),
            Component::RootDir => out.push(Path::new("/")),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(name) => out.push(name),
        }
    }
    out
}

type IoResult<T> = Result<T, String>;

fn io_err(path: &str, e: &std::io::Error) -> String {
    format!("{path}: {e}")
}

fn ensure_parent(path: &Path, display: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| io_err(display, &e))?;
        }
    }
    Ok(())
}

fn copy_dir_recursive(src: &Path, dst: &Path, display: &str) -> Result<(), String> {
    std::fs::create_dir_all(dst).map_err(|e| io_err(display, &e))?;
    // Walk first (cheap: one read_dir per directory), copying files in
    // a second phase so the copies can run in parallel.
    let mut files: Vec<(std::path::PathBuf, std::path::PathBuf)> = Vec::new();
    let mut stack = vec![(src.to_path_buf(), dst.to_path_buf())];
    while let Some((source_dir, target_dir)) = stack.pop() {
        let entries = std::fs::read_dir(&source_dir).map_err(|e| io_err(display, &e))?;
        for entry in entries {
            let entry = entry.map_err(|e| io_err(display, &e))?;
            let source_path = entry.path();
            let target_path = target_dir.join(entry.file_name());
            if entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {
                std::fs::create_dir_all(&target_path).map_err(|e| io_err(display, &e))?;
                stack.push((source_path, target_path));
            } else {
                files.push((source_path, target_path));
            }
        }
    }
    copy_files(files, display)
}

/// Copy the collected files, in parallel with the `parallel` feature
/// (a recursive copy is dominated by per-file metadata work, which
/// overlaps well). Small jobs stay sequential: the pool overhead would
/// outweigh the gain.
#[cfg(feature = "parallel")]
fn copy_files(
    files: Vec<(std::path::PathBuf, std::path::PathBuf)>,
    display: &str,
) -> Result<(), String> {
    use rayon::prelude::*;
    if files.len() < 64 {
        return copy_files_seq(files, display);
    }
    files.par_iter().try_for_each(|(source, target)| {
        std::fs::copy(source, target)
            .map(|_| ())
            .map_err(|e| io_err(display, &e))
    })
}

#[cfg(not(feature = "parallel"))]
fn copy_files(
    files: Vec<(std::path::PathBuf, std::path::PathBuf)>,
    display: &str,
) -> Result<(), String> {
    copy_files_seq(files, display)
}

fn copy_files_seq(
    files: Vec<(std::path::PathBuf, std::path::PathBuf)>,
    display: &str,
) -> Result<(), String> {
    for (source, target) in files {
        std::fs::copy(&source, &target).map_err(|e| io_err(display, &e))?;
    }
    Ok(())
}

fn temp_candidate(state: &IoState, kind: &str) -> PathBuf {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let base = match &state.root {
        Some(root) => root.clone(),
        None => std::env::temp_dir(),
    };
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0);
    base.join(format!(
        "ntek-{kind}-{}-{}-{nanos}",
        std::process::id(),
        COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ))
}

fn which_program(state: &IoState, program: &str) -> Option<String> {
    let has_separator = program.contains('/') || program.contains('\\');
    if has_separator || Path::new(program).is_absolute() {
        let resolved = state.resolve(program).ok()?;
        return resolved
            .is_file()
            .then(|| resolved.to_string_lossy().into_owned());
    }

    let path_var = std::env::var_os("PATH")?;
    let extensions: Vec<String> = if cfg!(windows) {
        let raw = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
        let mut exts = vec![String::new()];
        exts.extend(
            raw.split(';')
                .filter(|ext| !ext.is_empty())
                .map(str::to_string),
        );
        exts
    } else {
        vec![String::new()]
    };

    for dir in std::env::split_paths(&path_var) {
        for ext in &extensions {
            let candidate = dir.join(format!("{program}{ext}"));
            if candidate.is_file() {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let executable = std::fs::metadata(&candidate)
                        .map(|meta| meta.permissions().mode() & 0o111 != 0)
                        .unwrap_or(false);
                    if !executable {
                        continue;
                    }
                }
                return Some(candidate.to_string_lossy().into_owned());
            }
        }
    }
    None
}

// ---- exec with options -------------------------------------------------------

fn run_exec(
    argv: &[String],
    stdin_data: Option<String>,
    cwd: Option<PathBuf>,
    env_pairs: &[(String, String)],
) -> IoResult<String> {
    let Some(program) = argv.first() else {
        return Err("exec: empty command".to_string());
    };
    let mut cmd = std::process::Command::new(program);
    cmd.args(&argv[1..]);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    for (k, v) in env_pairs {
        cmd.env(k, v);
    }
    cmd.stdin(if stdin_data.is_some() {
        std::process::Stdio::piped()
    } else {
        std::process::Stdio::null()
    });
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("exec {program}: {e}"))?;
    if let Some(data) = &stdin_data {
        use std::io::Write as _;
        if let Some(mut sin) = child.stdin.take() {
            let _ = sin.write_all(data.as_bytes());
        }
    }
    let output = child
        .wait_with_output()
        .map_err(|e| format!("exec {program}: {e}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let code = output
            .status
            .code()
            .map(|c| c.to_string())
            .unwrap_or_else(|| "signal".to_string());
        Err(format!(
            "exit code {code}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

/// Start `argv` without waiting for it (fire-and-forget), returning the
/// child's process id. Output is discarded; the child keeps running
/// after the script exits.
fn run_detached(argv: &[String]) -> IoResult<i64> {
    let Some(program) = argv.first() else {
        return Err("exec_detached: empty command".to_string());
    };
    let child = std::process::Command::new(program)
        .args(&argv[1..])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("exec_detached {program}: {e}"))?;
    Ok(child.id() as i64)
}

/// Kill running processes by image name (e.g. `"shotr.exe"`).
/// `ok(true)` when at least one was killed, `ok(false)` when none was
/// running, `err(..)` on a real failure. Killed processes may take a
/// moment to release their files: a short `sleep_ms` after it is
/// sometimes still needed on Windows.
fn kill_process(image: &str) -> IoResult<bool> {
    #[cfg(windows)]
    {
        let output = std::process::Command::new("taskkill")
            .args(["/F", "/IM", image])
            .output()
            .map_err(|e| format!("kill_process {image}: {e}"))?;
        let mut msg = String::from_utf8_lossy(&output.stdout).into_owned();
        msg.push_str(&String::from_utf8_lossy(&output.stderr));
        if output.status.success() {
            return Ok(true);
        }
        // taskkill fails both when nothing matches and on real errors;
        // its message is what tells them apart.
        let lower = msg.to_lowercase();
        if lower.contains("not found") || lower.contains("no running") {
            Ok(false)
        } else {
            Err(format!("kill_process {image}: {}", msg.trim()))
        }
    }
    #[cfg(not(windows))]
    {
        let status = std::process::Command::new("pkill")
            .args(["-f", image])
            .status()
            .map_err(|e| format!("kill_process {image}: {e}"))?;
        match status.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false), // pkill: nothing matched
            other => Err(format!("kill_process {image}: pkill exited {other:?}")),
        }
    }
}

/// Parse `exec_with` options: `{stdin: str, cwd: str, env: {str: str}}`
/// (`null` values count as absent; env entries merge over the parent
/// environment). Unknown keys are an error.
fn parse_exec_opts(
    opts: &Value,
) -> Result<(Option<String>, Option<String>, Vec<(String, String)>), String> {
    let mut stdin_data = None;
    let mut cwd = None;
    let mut env_pairs = Vec::new();
    let Value::Object(obj) = opts else {
        if matches!(opts, Value::Null) {
            return Ok((None, None, Vec::new()));
        }
        return Err("exec_with: options must be an object".to_string());
    };
    for (key, val) in &obj.fields {
        match key.as_str() {
            "stdin" => {
                if !matches!(val, Value::Null) {
                    stdin_data = Some(
                        val.as_str()
                            .ok_or("exec_with: `stdin` must be a string")?
                            .to_string(),
                    );
                }
            }
            "cwd" => {
                if !matches!(val, Value::Null) {
                    cwd = Some(
                        val.as_str()
                            .ok_or("exec_with: `cwd` must be a string")?
                            .to_string(),
                    );
                }
            }
            "env" => {
                if matches!(val, Value::Null) {
                    continue;
                }
                let Value::Object(env_obj) = val else {
                    return Err("exec_with: `env` must be an object".to_string());
                };
                for (k, v) in &env_obj.fields {
                    let v = v
                        .as_str()
                        .ok_or("exec_with: `env` values must be strings")?;
                    env_pairs.push((k.clone(), v.to_string()));
                }
            }
            other => return Err(format!("exec_with: unknown option `{other}`")),
        }
    }
    Ok((stdin_data, cwd, env_pairs))
}

// ---- pure path helpers (lexical, `/`-separated output) -----------------------

fn slash_path(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

fn path_join_impl(parts: &[String]) -> String {
    let mut out = PathBuf::new();
    for part in parts {
        if !part.is_empty() {
            out.push(part);
        }
    }
    slash_path(&out)
}

fn path_dirname_impl(p: &str) -> String {
    Path::new(p).parent().map(slash_path).unwrap_or_default()
}

fn path_basename_impl(p: &str) -> String {
    Path::new(p)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn path_ext_impl(p: &str) -> String {
    Path::new(p)
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn path_with_ext_impl(p: &str, ext: &str) -> String {
    let mut pb = PathBuf::from(p);
    pb.set_extension(ext.trim_start_matches('.'));
    slash_path(&pb)
}

// ---- glob --------------------------------------------------------------------

fn segment_matches(pat: &str, text: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti, mut star, mut retry) = (0usize, 0usize, usize::MAX, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = pi;
            retry = ti;
            pi += 1;
        } else if star != usize::MAX {
            pi = star + 1;
            retry += 1;
            ti = retry;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn glob_display(segs: &[String], leading_slash: bool) -> String {
    let joined = segs.join("/");
    if leading_slash {
        format!("/{joined}")
    } else {
        joined
    }
}

fn glob_walk(
    dir: &Path,
    display: &mut Vec<String>,
    segs: &[&str],
    idx: usize,
    out: &mut Vec<String>,
    budget: &mut usize,
    depth: usize,
    leading_slash: bool,
) {
    if *budget == 0 || depth > 64 {
        return;
    }
    if idx == segs.len() {
        if dir.exists() {
            out.push(glob_display(display, leading_slash));
        }
        return;
    }
    let seg = segs[idx];
    if seg == "**" {
        glob_walk(
            dir,
            display,
            segs,
            idx + 1,
            out,
            budget,
            depth,
            leading_slash,
        );
        if let Ok(rd) = std::fs::read_dir(dir) {
            for entry in rd.flatten() {
                if !entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                    continue;
                }
                *budget = budget.saturating_sub(1);
                display.push(entry.file_name().to_string_lossy().into_owned());
                glob_walk(
                    &entry.path(),
                    display,
                    segs,
                    idx,
                    out,
                    budget,
                    depth + 1,
                    leading_slash,
                );
                display.pop();
                if *budget == 0 {
                    return;
                }
            }
        }
    } else if seg.contains('*') || seg.contains('?') {
        if let Ok(rd) = std::fs::read_dir(dir) {
            for entry in rd.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if segment_matches(seg, &name) {
                    display.push(name);
                    glob_walk(
                        &entry.path(),
                        display,
                        segs,
                        idx + 1,
                        out,
                        budget,
                        depth + 1,
                        leading_slash,
                    );
                    display.pop();
                }
                *budget = budget.saturating_sub(1);
                if *budget == 0 {
                    return;
                }
            }
        }
    } else {
        display.push(seg.to_string());
        glob_walk(
            &dir.join(seg),
            display,
            segs,
            idx + 1,
            out,
            budget,
            depth + 1,
            leading_slash,
        );
        display.pop();
    }
}

/// Match `pattern` (`*`/`?` per segment, `**` for any depth) against
/// the filesystem under the IO root; results are `/`-separated paths
/// in the pattern's own style (relative in, relative out), sorted.
/// Symlinked directories are not descended. Missing base = no matches.
fn glob_impl(state: &IoState, pattern: &str) -> IoResult<Vec<String>> {
    let pat = pattern.replace('\\', "/");
    if pat.is_empty() {
        return Ok(Vec::new());
    }
    let leading_slash = pat.starts_with('/');
    let segments: Vec<&str> = pat.split('/').filter(|s| !s.is_empty()).collect();
    if segments.is_empty() {
        return Ok(Vec::new());
    }
    let mut split = 0;
    while split < segments.len() && !segments[split].contains('*') && !segments[split].contains('?')
    {
        split += 1;
    }
    let mut display: Vec<String> = segments[..split].iter().map(|s| s.to_string()).collect();
    let base_display = glob_display(&display, leading_slash);
    let fs_base = if base_display.is_empty() {
        state.resolve(".")?
    } else {
        state.resolve(&base_display)?
    };
    let mut out: Vec<String> = Vec::new();
    let mut budget = 100_000usize;
    glob_walk(
        &fs_base,
        &mut display,
        &segments,
        split,
        &mut out,
        &mut budget,
        0,
        leading_slash,
    );
    out.sort();
    out.dedup();
    Ok(out)
}

// ---- ISO 8601 date/time (civil-date math, no crate) --------------------------

fn is_leap_year(y: i64) -> bool {
    y % 4 == 0 && (y % 100 != 0 || y % 400 == 0)
}

fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(y) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// Days since 1970-01-01 for a civil date (Hinnant's algorithm).
fn days_from_civil(y_in: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y_in - 1 } else { y_in };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9).rem_euclid(12);
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Inverse of [`days_from_civil`]: (year, month, day).
fn civil_from_days(z_in: i64) -> (i64, i64, i64) {
    let z = z_in + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn format_iso_ms(ms: i64) -> String {
    let secs = ms.div_euclid(1_000);
    let millis = ms.rem_euclid(1_000);
    let days = secs.div_euclid(86_400);
    let day_secs = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{millis:03}Z",
        day_secs / 3_600,
        (day_secs % 3_600) / 60,
        day_secs % 60
    )
}

fn parse_iso_ms(text: &str) -> Option<i64> {
    let b = text.as_bytes();
    fn digits(b: &[u8], start: usize, len: usize) -> Option<i64> {
        let slice = b.get(start..start + len)?;
        if !slice.iter().all(|c| c.is_ascii_digit()) {
            return None;
        }
        slice.iter().try_fold(0i64, |acc, c| {
            acc.checked_mul(10)
                .and_then(|a| a.checked_add((c - b'0') as i64))
        })
    }
    if b.len() < 16 {
        return None;
    }
    let year = digits(b, 0, 4)?;
    if b[4] != b'-' {
        return None;
    }
    let month = digits(b, 5, 2)?;
    if b[7] != b'-' {
        return None;
    }
    let day = digits(b, 8, 2)?;
    if b[10] != b'T' && b[10] != b' ' {
        return None;
    }
    let hour = digits(b, 11, 2)?;
    if b[13] != b':' {
        return None;
    }
    let minute = digits(b, 14, 2)?;
    let mut idx = 16;
    let mut sec = 0i64;
    if b.get(idx) == Some(&b':') {
        sec = digits(b, idx + 1, 2)?;
        idx += 3;
    }
    let mut frac_ms = 0i64;
    if b.get(idx) == Some(&b'.') {
        let start = idx + 1;
        let mut end = start;
        while b.get(end).is_some_and(|c| c.is_ascii_digit()) {
            end += 1;
        }
        if end == start {
            return None;
        }
        let mut scale = 100i64;
        for c in &b[start..end] {
            if scale > 0 {
                frac_ms += (c - b'0') as i64 * scale;
                scale /= 10;
            }
        }
        idx = end;
    }
    let mut offset_secs = 0i64;
    match b.get(idx) {
        None => {}
        Some(b'Z') | Some(b'z') => {
            idx += 1;
        }
        Some(&sign @ (b'+' | b'-')) => {
            let oh = digits(b, idx + 1, 2)?;
            idx += 3;
            if b.get(idx) == Some(&b':') {
                idx += 1;
            }
            let om = if idx < b.len() { digits(b, idx, 2)? } else { 0 };
            if idx < b.len() {
                idx += 2;
            }
            if oh > 23 || om > 59 {
                return None;
            }
            offset_secs = oh * 3_600 + om * 60;
            if sign == b'-' {
                offset_secs = -offset_secs;
            }
        }
        _ => return None,
    }
    if idx != b.len() {
        return None;
    }
    if !(1..=12).contains(&month) || day < 1 || day > days_in_month(year, month) {
        return None;
    }
    if hour > 23 || minute > 59 || sec > 59 {
        return None;
    }
    let days = days_from_civil(year, month, day);
    Some((days * 86_400 + hour * 3_600 + minute * 60 + sec - offset_secs) * 1_000 + frac_ms)
}

/// Register the IO host functions on `engine` per `options`.
/// Registered names: `read_file`, `write_file`, `append_file`,
/// `read_lines`, `list_dir`, `file_exists`, `is_dir`, `make_dir`,
/// `remove_file`, `remove_dir`, `move_path`, `copy_file`, `copy_dir`,
/// `file_info`, `touch`, `temp_dir`, `temp_file`, `which`, `env`, `cwd`,
/// `args`, `read_stdin`, `read_line`, `eprint`, `now_ms`,
/// the lexical `path_*` helpers, `glob`, `now_iso`/`format_iso`/
/// `parse_iso`, plus `exit`/`exec`/`exec_with`/`exec_detached`/
/// `kill_process` when allowed.
/// (No `set_env`: mutating the process environment is not offered.)
pub fn register_io_fns(engine: &mut Engine, options: IoOptions) -> &mut Engine {
    let state = Arc::new(IoState::new(options.fs_root));
    let args = Arc::new(options.args);

    {
        let st = Arc::clone(&state);
        engine.register_fn("read_file", move |path: String| -> IoResult<String> {
            let resolved = st.resolve(&path)?;
            std::fs::read_to_string(&resolved).map_err(|e| io_err(&path, &e))
        });
    }
    {
        let st = Arc::clone(&state);
        engine.register_fn(
            "write_file",
            move |path: String, content: String| -> IoResult<()> {
                let resolved = st.resolve(&path)?;
                if let Some(parent) = resolved.parent() {
                    if !parent.as_os_str().is_empty() {
                        std::fs::create_dir_all(parent).map_err(|e| io_err(&path, &e))?;
                    }
                }
                std::fs::write(&resolved, content).map_err(|e| io_err(&path, &e))
            },
        );
    }
    {
        let st = Arc::clone(&state);
        engine.register_fn(
            "append_file",
            move |path: String, content: String| -> IoResult<()> {
                let resolved = st.resolve(&path)?;
                if let Some(parent) = resolved.parent() {
                    if !parent.as_os_str().is_empty() {
                        std::fs::create_dir_all(parent).map_err(|e| io_err(&path, &e))?;
                    }
                }
                use std::io::Write;
                let mut f = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&resolved)
                    .map_err(|e| io_err(&path, &e))?;
                f.write_all(content.as_bytes())
                    .map_err(|e| io_err(&path, &e))
            },
        );
    }
    {
        let st = Arc::clone(&state);
        engine.register_fn("read_lines", move |path: String| -> IoResult<Vec<String>> {
            let resolved = st.resolve(&path)?;
            let text = std::fs::read_to_string(&resolved).map_err(|e| io_err(&path, &e))?;
            Ok(text.lines().map(str::to_string).collect())
        });
    }
    {
        let st = Arc::clone(&state);
        engine.register_fn("list_dir", move |path: String| -> IoResult<Vec<String>> {
            let resolved = st.resolve(&path)?;
            let mut names: Vec<String> = Vec::new();
            let rd = std::fs::read_dir(&resolved).map_err(|e| io_err(&path, &e))?;
            for entry in rd {
                let entry = entry.map_err(|e| io_err(&path, &e))?;
                names.push(entry.file_name().to_string_lossy().into_owned());
            }
            names.sort();
            Ok(names)
        });
    }
    {
        let st = Arc::clone(&state);
        engine.register_fn("file_exists", move |path: String| -> bool {
            st.resolve(&path).map(|p| p.exists()).unwrap_or(false)
        });
    }
    {
        let st = Arc::clone(&state);
        engine.register_fn("is_dir", move |path: String| -> bool {
            st.resolve(&path).map(|p| p.is_dir()).unwrap_or(false)
        });
    }
    {
        let st = Arc::clone(&state);
        engine.register_fn("make_dir", move |path: String| -> IoResult<()> {
            let resolved = st.resolve(&path)?;
            std::fs::create_dir_all(&resolved).map_err(|e| io_err(&path, &e))
        });
    }
    {
        let st = Arc::clone(&state);
        engine.register_fn("remove_file", move |path: String| -> IoResult<()> {
            let resolved = st.resolve(&path)?;
            std::fs::remove_file(&resolved).map_err(|e| io_err(&path, &e))
        });
    }
    {
        let st = Arc::clone(&state);
        engine.register_fn("remove_dir", move |path: String| -> IoResult<()> {
            let resolved = st.resolve(&path)?;
            std::fs::remove_dir_all(&resolved).map_err(|e| io_err(&path, &e))
        });
    }
    {
        let st = Arc::clone(&state);
        engine.register_fn(
            "move_path",
            move |src: String, dst: String| -> IoResult<()> {
                let source = st.resolve(&src)?;
                let target = st.resolve(&dst)?;
                ensure_parent(&target, &dst)?;
                std::fs::rename(&source, &target).map_err(|e| format!("{src} -> {dst}: {e}"))
            },
        );
    }
    {
        let st = Arc::clone(&state);
        engine.register_fn(
            "copy_file",
            move |src: String, dst: String| -> IoResult<()> {
                let source = st.resolve(&src)?;
                let target = st.resolve(&dst)?;
                ensure_parent(&target, &dst)?;
                std::fs::copy(&source, &target)
                    .map(|_| ())
                    .map_err(|e| format!("{src} -> {dst}: {e}"))
            },
        );
    }
    {
        let st = Arc::clone(&state);
        engine.register_fn(
            "copy_dir",
            move |src: String, dst: String| -> IoResult<()> {
                let source = st.resolve(&src)?;
                let target = st.resolve(&dst)?;
                copy_dir_recursive(&source, &target, &src)
            },
        );
    }
    {
        let st = Arc::clone(&state);
        engine.register_fn("file_info", move |path: String| -> IoResult<Value> {
            let resolved = st.resolve(&path)?;
            let meta = std::fs::metadata(&resolved).map_err(|e| io_err(&path, &e))?;
            let modified_ms = meta
                .modified()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|duration| duration.as_millis() as i64)
                .unwrap_or(0);
            Ok(Value::json_object([
                ("size", Value::Int(meta.len() as i64)),
                ("modified_ms", Value::Int(modified_ms)),
                ("is_dir", Value::Bool(meta.is_dir())),
            ]))
        });
    }
    {
        let st = Arc::clone(&state);
        engine.register_fn("touch", move |path: String| -> IoResult<()> {
            let resolved = st.resolve(&path)?;
            if let Some(parent) = resolved.parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent).map_err(|e| io_err(&path, &e))?;
                }
            }
            let file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&resolved)
                .map_err(|e| io_err(&path, &e))?;
            let now = std::time::SystemTime::now();
            let times = std::fs::FileTimes::new()
                .set_accessed(now)
                .set_modified(now);
            file.set_times(times).map_err(|e| io_err(&path, &e))
        });
    }
    {
        let st = Arc::clone(&state);
        engine.register_fn("temp_dir", move || -> IoResult<String> {
            if let Some(root) = &st.root {
                std::fs::create_dir_all(root).map_err(|e| io_err(&root.to_string_lossy(), &e))?;
            }
            for _ in 0..1024 {
                let candidate = temp_candidate(&st, "dir");
                match std::fs::create_dir(&candidate) {
                    Ok(()) => return Ok(candidate.to_string_lossy().into_owned()),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(e) => return Err(io_err(&candidate.to_string_lossy(), &e)),
                }
            }
            Err("temp_dir: could not allocate a unique directory".to_string())
        });
    }
    {
        let st = Arc::clone(&state);
        engine.register_fn("temp_file", move || -> IoResult<String> {
            if let Some(root) = &st.root {
                std::fs::create_dir_all(root).map_err(|e| io_err(&root.to_string_lossy(), &e))?;
            }
            for _ in 0..1024 {
                let candidate = temp_candidate(&st, "file");
                match std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&candidate)
                {
                    Ok(_) => return Ok(candidate.to_string_lossy().into_owned()),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(e) => return Err(io_err(&candidate.to_string_lossy(), &e)),
                }
            }
            Err("temp_file: could not allocate a unique file".to_string())
        });
    }
    {
        let st = Arc::clone(&state);
        engine.register_fn("which", move |program: String| -> Option<String> {
            which_program(&st, &program)
        });
    }

    engine.register_fn("env", |name: String| -> Option<String> {
        std::env::var(name).ok()
    });
    engine.register_fn("cwd", || -> IoResult<String> {
        std::env::current_dir()
            .map(|p| p.to_string_lossy().into_owned())
            .map_err(|e| e.to_string())
    });
    {
        let args = Arc::clone(&args);
        engine.register_fn("args", move || -> Vec<String> { (*args).clone() });
    }
    engine.register_fn("read_stdin", || -> String {
        let mut text = String::new();
        let _ = std::io::stdin().lock().read_to_string(&mut text);
        text
    });
    engine.register_fn("read_line", || -> Option<String> {
        let mut buf = String::new();
        match std::io::stdin().read_line(&mut buf) {
            Ok(0) | Err(_) => None,
            Ok(_) => {
                if buf.ends_with('\n') {
                    buf.pop();
                    if buf.ends_with('\r') {
                        buf.pop();
                    }
                }
                Some(buf)
            }
        }
    });
    engine.register_fn("eprint", |text: String| {
        eprint!("{text}\n");
    });
    engine.register_fn("now_ms", || -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
    });
    // `sleep_ms` is a core builtin (interruptible by abort/limits);
    // it is deliberately not registered here to avoid a duplicate.

    // Pure lexical path helpers (no filesystem access; `/` output).
    engine.register_fn("path_join", |parts: Vec<String>| -> String {
        path_join_impl(&parts)
    });
    engine.register_fn("path_dirname", |p: String| -> String {
        path_dirname_impl(&p)
    });
    engine.register_fn("path_basename", |p: String| -> String {
        path_basename_impl(&p)
    });
    engine.register_fn("path_ext", |p: String| -> String { path_ext_impl(&p) });
    engine.register_fn("path_with_ext", |p: String, ext: String| -> String {
        path_with_ext_impl(&p, &ext)
    });
    {
        let st = Arc::clone(&state);
        engine.register_fn("glob", move |pattern: String| -> IoResult<Vec<String>> {
            glob_impl(&st, &pattern)
        });
    }
    engine.register_fn("now_iso", || -> String {
        let ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        format_iso_ms(ms)
    });
    engine.register_fn("format_iso", |ms: i64| -> String { format_iso_ms(ms) });
    engine.register_fn("parse_iso", |text: String| -> Option<i64> {
        parse_iso_ms(&text)
    });

    // Documentation for `ntek dump-hosts` / `ntek help io` / editor hover.
    for (name, doc) in [
        ("read_file", "Read a whole file as text."),
        (
            "write_file",
            "Write text to a file (creates or replaces it).",
        ),
        ("append_file", "Append text to a file."),
        ("read_lines", "Read a file as a list of lines."),
        ("list_dir", "List a directory's entries (sorted names)."),
        ("file_exists", "Whether a path exists."),
        ("is_dir", "Whether a path is a directory."),
        ("make_dir", "Create a directory (and its parents)."),
        ("remove_file", "Delete a file."),
        ("remove_dir", "Delete a directory."),
        ("move_path", "Move or rename a path."),
        ("copy_file", "Copy a file."),
        ("copy_dir", "Copy a directory recursively."),
        (
            "file_info",
            "Size and timestamps of a path as a json object.",
        ),
        ("touch", "Create an empty file or update its timestamp."),
        ("temp_dir", "A fresh directory in the system temp folder."),
        ("temp_file", "A fresh file path in the system temp folder."),
        ("which", "Locate a program on PATH."),
        ("env", "Read an environment variable (none when unset)."),
        ("cwd", "The current working directory."),
        ("args", "The script's arguments after the file name."),
        ("read_stdin", "Read all of standard input as text."),
        ("read_line", "Read one line from standard input."),
        ("eprint", "Write a line to stderr."),
        ("now_ms", "Current time as epoch milliseconds."),
        ("path_join", "Join path parts with `/`."),
        ("path_dirname", "The directory part of a path."),
        ("path_basename", "The file name part of a path."),
        ("path_ext", "The extension after the last dot (or empty)."),
        ("path_with_ext", "Swap a path's extension."),
        (
            "glob",
            "Find files by pattern (* and ? within a folder, ** across).",
        ),
        ("now_iso", "Current time as ISO-8601 text."),
        ("format_iso", "Format epoch milliseconds as ISO-8601 text."),
        (
            "parse_iso",
            "Parse ISO-8601 text to epoch milliseconds (none when invalid).",
        ),
        ("exit", "Exit the process with a status code (opt-in)."),
        ("exec", "Run a program and capture its stdout (opt-in)."),
        (
            "exec_with",
            "Run a program with stdin/cwd/env options (opt-in).",
        ),
    ] {
        // Some functions are opt-in (args, exit, exec); document only
        // what this engine actually registered.
        if engine.has_fn(name) {
            engine.set_host_doc(name, doc);
        }
    }

    if options.allow_exit {
        engine.register_fn("exit", |code: i64| -> () {
            std::process::exit(code as i32);
        });
    }
    if options.allow_exec {
        engine.register_fn("exec", |argv: Vec<String>| -> IoResult<String> {
            run_exec(&argv, None, None, &[])
        });
        let st = Arc::clone(&state);
        engine.register_fn(
            "exec_with",
            move |argv: Vec<String>, opts: Value| -> IoResult<String> {
                let (stdin_data, cwd_s, env_pairs) = parse_exec_opts(&opts)?;
                let cwd = match cwd_s {
                    Some(p) => Some(st.resolve(&p)?),
                    None => None,
                };
                run_exec(&argv, stdin_data, cwd, &env_pairs)
            },
        );
        engine.register_fn("exec_detached", |argv: Vec<String>| -> IoResult<i64> {
            run_detached(&argv)
        });
        engine.register_fn("kill_process", |image: String| -> IoResult<bool> {
            kill_process(&image)
        });
        // Streaming exec: the script's closure gets each stdout or stderr
        // line as it arrives. Keep the line bytes as text, including ANSI
        // color escapes; the caller's `print(line)` forwards those escapes.
        engine.register_callback_fn(
            "exec_lines",
            vec![
                Type::Vec(Box::new(Type::Str)),
                Type::Function(vec![Type::Str, Type::Str], Box::new(Type::Void)),
            ],
            Type::Result(Box::new(Type::Int), Box::new(Type::Str)),
            |ctx, args| {
                let argv: Vec<String> =
                    <Vec<String> as crate::FromValue>::from_value(args[0].clone())?;
                let on_line = args[1].clone();
                let Some(program) = argv.first() else {
                    return Ok(Value::Result(Err(Box::new(Value::Str(
                        "exec_lines: empty command".to_string(),
                    )))));
                };
                let mut child = std::process::Command::new(program)
                    .args(&argv[1..])
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::piped())
                    .spawn()
                    .map_err(|e| Error::host(format!("exec_lines {program}: {e}")))?;
                let stdout = child.stdout.take().expect("piped stdout");
                let stderr = child.stderr.take().expect("piped stderr");
                // Read both pipes at once: either one can fill and block
                // the child. Funnel their lines back to this thread because
                // the callback must run in the current interpreter context.
                let (line_tx, line_rx) = std::sync::mpsc::channel::<(String, String)>();
                let stdout_tx = line_tx.clone();
                let stdout_reader = std::thread::spawn(move || {
                    for line in std::io::BufReader::new(stdout).lines() {
                        match line {
                            Ok(line) => {
                                if stdout_tx.send((line, String::new())).is_err() {
                                    break;
                                }
                            }
                            Err(_) => break,
                        }
                    }
                });
                let stderr_reader = std::thread::spawn(move || {
                    let mut text = String::new();
                    for line in std::io::BufReader::new(stderr).lines() {
                        match line {
                            Ok(line) => {
                                text.push_str(&line);
                                text.push('\n');
                                if line_tx.send((String::new(), line)).is_err() {
                                    break;
                                }
                            }
                            Err(_) => break,
                        }
                    }
                    text
                });
                let mut callback_error: Option<Error> = None;
                for (out, err) in line_rx {
                    if callback_error.is_none() {
                        if let Err(e) = ctx.call(
                            &on_line,
                            vec![Value::Str(out.into()), Value::Str(err.into())],
                        ) {
                            callback_error = Some(e);
                        }
                    }
                }
                let _ = stdout_reader.join();
                let stderr_text = stderr_reader.join().unwrap_or_default().trim().to_string();
                let status = child
                    .wait()
                    .map_err(|e| Error::host(format!("exec_lines {program}: {e}")))?;
                if let Some(e) = callback_error {
                    return Err(e);
                }
                Ok(Value::Result(match status.code() {
                    Some(0) => Ok(Box::new(Value::Int(0))),
                    Some(code) => Err(Box::new(Value::Str(format!(
                        "exit code {code}: {stderr_text}"
                    )))),
                    None => Err(Box::new(Value::Str(
                        "the program was terminated".to_string(),
                    ))),
                }))
            },
        );
    }

    engine
}
