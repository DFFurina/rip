// rip 入口
#![allow(dead_code)]
mod cli;
mod core;

fn main() {
    std::process::exit(cli::run());
}
