// 日志汇聚：--log 指定的追加日志文件
//
// 控制台输出仍由各调用点自己打（diagln! 会同时打控制台和文件）；
// 本模块只管文件 sink，没给 --log 时所有函数都是空操作。
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use super::error::{Result, RipError};

static SINK: OnceLock<Mutex<Option<File>>> = OnceLock::new();
static CTX: OnceLock<Mutex<String>> = OnceLock::new();

fn sink() -> &'static Mutex<Option<File>> {
    SINK.get_or_init(|| Mutex::new(None))
}

fn ctx_cell() -> &'static Mutex<String> {
    CTX.get_or_init(|| Mutex::new(String::new()))
}

/// 以追加方式打开 --log 的文件；打不开返回 ERROR 文案（调用方打印后退出 1）
pub fn set_file(p: &Path) -> Result<()> {
    let f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(p)
        .map_err(|e| RipError::Msg(format!("ERROR: cannot open log file {}: {e}", p.display())))?;
    *sink().lock().unwrap_or_else(|e| e.into_inner()) = Some(f);
    Ok(())
}

/// 是否已接入日志文件
pub fn is_on() -> bool {
    sink().lock().map(|g| g.is_some()).unwrap_or(false)
}

/// 记一行 INFO；无 sink 时什么都不做
pub fn line(msg: &str) {
    at("INFO", msg);
}

/// 记一行 WARNING；无 sink 时什么都不做
pub fn warn(msg: &str) {
    at("WARNING", strip(msg, "WARNING: "));
}

/// 记一行 ERROR；无 sink 时什么都不做
pub fn err(msg: &str) {
    at("ERROR", strip(msg, "ERROR: "));
}

/// 级别已经单独成列，正文里不再重复 "WARNING: "/"ERROR: " 前缀
fn strip<'a>(msg: &'a str, pre: &str) -> &'a str {
    msg.strip_prefix(pre).unwrap_or(msg)
}

/// 按级别记一行：`<YYYY-MM-DD HH:MM:SS,mmm> <LEVEL> <message>`
pub fn at(level: &str, msg: &str) {
    let mut g = sink().lock().unwrap_or_else(|e| e.into_inner());
    let Some(f) = g.as_mut() else {
        return;
    };
    let _ = writeln!(f, "{} {level} {msg}", stamp());
}

/// 出错位置上下文（最后设置者生效），供 --debug 行使用
pub fn set_ctx(s: impl Into<String>) {
    *ctx_cell().lock().unwrap_or_else(|e| e.into_inner()) = s.into();
}

/// 当前上下文，未设置时给 unknown
pub fn ctx() -> String {
    let g = ctx_cell().lock().unwrap_or_else(|e| e.into_inner());
    if g.is_empty() {
        "unknown".to_string()
    } else {
        g.clone()
    }
}

/// 本地时间戳 "YYYY-MM-DD HH:MM:SS,mmm"
pub fn stamp() -> String {
    let (y, mo, d, h, mi, s, ms) = now_local();
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02},{ms:03}")
}

#[cfg(windows)]
fn now_local() -> (i32, u32, u32, u32, u32, u32, u32) {
    #[repr(C)]
    struct SysTime {
        y: u16,
        mo: u16,
        dow: u16,
        d: u16,
        h: u16,
        mi: u16,
        s: u16,
        ms: u16,
    }
    extern "system" {
        fn GetLocalTime(t: *mut SysTime);
    }
    let mut t = SysTime {
        y: 0,
        mo: 0,
        dow: 0,
        d: 0,
        h: 0,
        mi: 0,
        s: 0,
        ms: 0,
    };
    unsafe { GetLocalTime(&mut t) };
    (
        t.y as i32,
        t.mo as u32,
        t.d as u32,
        t.h as u32,
        t.mi as u32,
        t.s as u32,
        t.ms as u32,
    )
}

/// 非 Windows 没有标准库的本地时区，退化成 UTC
#[cfg(not(windows))]
fn now_local() -> (i32, u32, u32, u32, u32, u32, u32) {
    utc_parts()
}

/// UTC 当前时刻 -> (年,月,日,时,分,秒,毫秒)。与平台无关，始终参与编译与单测
fn utc_parts() -> (i32, u32, u32, u32, u32, u32, u32) {
    let d = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = d.as_secs() as i64;
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let (y, mo, dd) = civil_from_days(days);
    (
        y,
        mo,
        dd,
        (rem / 3600) as u32,
        ((rem % 3600) / 60) as u32,
        (rem % 60) as u32,
        d.subsec_millis(),
    )
}

/// 以 1970-01-01 为原点的天数 -> 公历年月日
fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    ((if m <= 2 { y + 1 } else { y }) as i32, m, d)
}

/// 同时打 stderr 与 --log 文件；控制台字节与直接用 eprintln! 一致
#[macro_export]
macro_rules! diagln {
    ($($arg:tt)*) => {{
        let __m = ::std::format!($($arg)*);
        ::std::eprintln!("{__m}");
        $crate::core::log::line(&__m);
    }};
}

/// 同 diagln!，但文件里按 WARNING 级别记
#[macro_export]
macro_rules! diagwarn {
    ($($arg:tt)*) => {{
        let __m = ::std::format!($($arg)*);
        ::std::eprintln!("{__m}");
        $crate::core::log::warn(&__m);
    }};
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    // 全局 sink 是进程级的，日志用例串行跑
    static LOCK: Mutex<()> = Mutex::new(());

    fn reset() {
        *sink().lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// 日历换算：与平台无关，Windows 上也要跑（CI 的 Linux/macOS 同样执行）
    #[test]
    fn civil_date_math() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19723), (2024, 1, 1));
        assert_eq!(civil_from_days(20647), (2026, 7, 13));
        assert_eq!(civil_from_days(-1), (1969, 12, 31));
        let t = utc_parts();
        assert!((1969..2100).contains(&t.0), "{t:?}");
        assert!((1..=12).contains(&t.1), "{t:?}");
        assert!((1..=31).contains(&t.2), "{t:?}");
    }

    /// 23 字符时间戳 "YYYY-MM-DD HH:MM:SS,mmm"
    fn is_stamp(s: &str) -> bool {
        s.len() == 23
            && s.bytes().enumerate().all(|(i, c)| match i {
                4 | 7 => c == b'-',
                10 => c == b' ',
                13 | 16 => c == b':',
                19 => c == b',',
                _ => c.is_ascii_digit(),
            })
    }

    /// 时间戳形如 2026-12-09 17:55:18,123
    #[test]
    fn stamp_format() {
        let s = stamp();
        assert!(is_stamp(&s), "{s}");
    }

    /// --log 行格式：时间戳 + 级别 + 消息
    #[test]
    fn line_format() {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset();
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("rip.log");
        set_file(&p).unwrap();
        assert!(is_on());
        line("  Downloading six-1.17.0-py2.py3-none-any.whl (11 kB)");
        warn("bad proxy");
        err("ERROR: nope");
        let s = std::fs::read_to_string(&p).unwrap();
        let ls: Vec<&str> = s.lines().collect();
        assert_eq!(ls.len(), 3, "{s}");
        assert!(ls[0].ends_with(" INFO   Downloading six-1.17.0-py2.py3-none-any.whl (11 kB)"));
        assert!(ls[1].ends_with(" WARNING bad proxy"));
        assert!(ls[2].ends_with(" ERROR nope"));
        for l in &ls {
            assert!(is_stamp(&l[..23]), "{l}");
        }
        reset();
    }

    /// 没给 --log 时一切静默：不建文件、不写内容
    #[test]
    fn silent_without_sink() {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset();
        assert!(!is_on());
        line("should go nowhere");
        warn("should go nowhere");
        at("DEBUG", "should go nowhere");
        assert!(!is_on());
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("rip.log");
        set_file(&p).unwrap();
        line("written");
        let s = std::fs::read_to_string(&p).unwrap();
        assert_eq!(s.lines().count(), 1, "{s}");
        assert!(s.contains(" written"));
        reset();
    }

    /// 打不开的路径给出 pip 风格 ERROR 文案
    #[test]
    fn open_failure_message() {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset();
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("no-such-dir").join("rip.log");
        let e = set_file(&p).unwrap_err();
        let m = e.to_string();
        assert!(m.starts_with("ERROR: cannot open log file "), "{m}");
        assert!(m.contains("no-such-dir"), "{m}");
        reset();
    }
}
