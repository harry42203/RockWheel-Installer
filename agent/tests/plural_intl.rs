//! The helper's plural rules against JavaScript's Intl.PluralRules, which
//! the window uses: every catalog's language, numbers 0–1200 and some
//! large ones. Skipped when deno isn't installed.

use std::path::Path;
use std::process::Command;

#[test]
fn plural_rules_agree_with_intl() {
    let deno = std::env::var("DENO").unwrap_or_else(|_| "deno".into());
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../app/ui/i18n");
    let mut tags: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter_map(|n| n.strip_suffix(".js").map(str::to_string))
        .filter(|t| t != "args")
        .collect();
    tags.sort();
    assert!(tags.len() >= 40, "{tags:?}");
    let mut numbers: Vec<u64> = (0..=1200).collect();
    numbers.extend([1_000_000, 2_000_000, 1_000_001, 10_000_000, 100_021, 1_000_011]);
    let script = format!(
        "const tags = {}; const ns = {}; const out = {{}}; for (const t of tags) {{ const r = new Intl.PluralRules(t); out[t] = ns.map((n) => r.select(n)); }} console.log(JSON.stringify(out));",
        serde_json::to_string(&tags).unwrap(),
        serde_json::to_string(&numbers).unwrap()
    );
    let out = match Command::new(&deno).args(["eval", "--quiet", &script]).output() {
        Ok(o) if o.status.success() => o.stdout,
        Ok(o) => panic!("deno: {}", String::from_utf8_lossy(&o.stderr)),
        Err(_) => {
            eprintln!("deno isn't installed: skipped");
            return;
        }
    };
    let want: std::collections::HashMap<String, Vec<String>> = serde_json::from_slice(&out).unwrap();
    let mut bad = Vec::new();
    for t in &tags {
        for (n, cat) in numbers.iter().zip(&want[t]) {
            let got = rw_agent::plural::category(t, *n);
            if got != cat {
                bad.push(format!("{t} {n}: {got}, Intl {cat}"));
            }
        }
    }
    assert!(bad.is_empty(), "{} differences, first: {:?}", bad.len(), &bad[..bad.len().min(20)]);
}
