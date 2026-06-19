//! 架构依赖护栏：soul crate 源码禁直接碰机制（process/reqwest/fs）。红灯 = 老思路退化。
use std::fs;
use std::path::Path;

fn scan(dir: &Path, forbidden: &[&str], hits: &mut Vec<String>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            scan(&path, forbidden, hits);
        } else if path.extension().map(|e| e == "rs").unwrap_or(false) {
            let src = fs::read_to_string(&path).unwrap();
            for (i, line) in src.lines().enumerate() {
                // 跳过测试与本守则注释行
                if line.trim_start().starts_with("//") {
                    continue;
                }
                for f in forbidden {
                    if line.contains(f) {
                        hits.push(format!("{}:{} -> {}", path.display(), i + 1, f));
                    }
                }
            }
        }
    }
}

#[test]
fn soul_does_not_touch_mechanism_directly() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let forbidden = ["reqwest", "std::process", "tokio::process", "std::fs", "tokio::fs", "nix::", "libc::"];
    let mut hits = Vec::new();
    scan(&src, &forbidden, &mut hits);
    assert!(hits.is_empty(), "soul 层禁直接碰机制(应经 mechanism trait):\n{}", hits.join("\n"));
}
