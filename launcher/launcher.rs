// 控制台脚本启动器：读取自身文件尾部载荷，转发参数调用目标 python
// 载荷格式: <exe bytes><MARKER><python_exe>\n<arg1>\n<arg2>...\n
const MARKER: &[u8] = b"\n##!RIP-LAUNCH-V1!##\n";

fn tail_after_marker(data: &[u8]) -> Option<&[u8]> {
    if data.len() < MARKER.len() {
        return None;
    }
    let mut i = data.len() - MARKER.len();
    loop {
        if &data[i..i + MARKER.len()] == MARKER {
            return Some(&data[i + MARKER.len()..]);
        }
        if i == 0 {
            return None;
        }
        i -= 1;
    }
}

fn main() {
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("rip-launcher: cannot locate self: {e}");
            std::process::exit(1);
        }
    };
    let data = match std::fs::read(&exe) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("rip-launcher: cannot read self: {e}");
            std::process::exit(1);
        }
    };
    let payload = match tail_after_marker(&data) {
        Some(p) => p,
        None => {
            eprintln!("rip-launcher: no payload found in {exe:?}");
            std::process::exit(1);
        }
    };
    let text = String::from_utf8_lossy(payload);
    let mut parts: Vec<String> = text
        .split('\n')
        .map(|s| s.trim_end_matches('\r').to_string())
        .collect();
    while parts.last().map(|s| s.is_empty()).unwrap_or(false) {
        parts.pop();
    }
    if parts.is_empty() {
        eprintln!("rip-launcher: empty payload");
        std::process::exit(1);
    }
    let python = parts.remove(0);
    let mut cmd = std::process::Command::new(&python);
    cmd.args(&parts);
    cmd.args(std::env::args().skip(1));
    match cmd.status() {
        Ok(st) => std::process::exit(st.code().unwrap_or(0)),
        Err(e) => {
            eprintln!("rip-launcher: failed to run {python}: {e}");
            std::process::exit(1);
        }
    }
}
