// 编译期把 launcher/launcher.rs 编译成独立小 exe，供 rip 嵌入用于生成 Windows 控制台脚本
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let src = PathBuf::from("launcher/launcher.rs");
    println!("cargo:rerun-if-changed=launcher/launcher.rs");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let exe = out_dir.join("rip-launcher.exe");
        let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
        let st = Command::new(rustc)
            .args(["-O", "--edition", "2021", "-C", "panic=abort", "-o"])
            .arg(&exe)
            .arg(&src)
            .status()
            .expect("failed to run rustc for launcher");
        assert!(st.success(), "launcher build failed");
    }
}
